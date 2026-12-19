// SPDX-License-Identifier: AGPL-3.0-only
//! Rows written for an [`Operator`]: a person at the machine running one of ERPCraft's own
//! programs (the set-up program, `erpcraft-admin`), with no ERPCraft user signed in.
//!
//! Such a row is a system row: `system_actor` names the program, as for any part of ERPCraft
//! that acts by itself, and `os_user` (`erpcraft-db`'s
//! `migrations/20261223090000_operator_actor.sql`) names the operating-system account that ran
//! it. The application role may not write that column, so these functions work only on a
//! connection acting as the tables' owner, which the set-up program is.
//!
//! - [`record_by_operator`] is [`crate::record`] for an operator: the same diff and the same
//!   rules for sensitive and personal fields.
//! - [`record_tenant_created`] writes the row of a new tenant. `tenants` is not a record type, so
//!   there is no definition to diff by: the row holds what a tenant is, its name.
//! - [`record_password_set_by_operator`] writes the security event of a password the operator
//!   set, a `password_reset` with no acting user.
//! - [`record_agent_key_by_operator`] writes the security event of an agent key the operator made
//!   or revoked, naming the key and its user. Nobody else may make or revoke one.
//!
//! Each is called inside the transaction that makes the change, after the change, so the row
//! commits or rolls back with it. None can carry a password, a key or the hash of either.

use erpcraft_auth::{AgentKeyId, TenantId, UserId};
use erpcraft_core::audit::{Changes, FieldChange, Operation};
use erpcraft_meta::Schema;
use serde_json::Value;
use sqlx::PgConnection;

use crate::error::AuditLogError;
use crate::security::PASSWORD_RESET;
use crate::write::{Actor, AuditId, Entry, is_snake_word, write_row};

/// The most characters of an account name a row keeps (`os_user` is `varchar(255)`).
pub const MAX_OS_USER_CHARS: usize = 255;

/// What a row says when the program could not learn the account that ran it.
pub const UNKNOWN_OS_USER: &str = "unknown";

/// The `record_type` of a tenant's own row: the name of its table, which erpcraft-meta reserves,
/// so no record type of the schema can ever have it.
pub const TENANT_RECORD_TYPE: &str = "tenants";

/// The field a tenant's row says was set.
const TENANT_NAME_FIELD: &str = "name";

const INSERT_TENANT: &str = "INSERT INTO audit_log \
     (tenant_id, record_type, record_id, record_name, operation, system_actor, os_user, changes) \
     VALUES ($1, $2, $1, $3, $4, $5, $6, $7::jsonb) RETURNING id";

const INSERT_PASSWORD_SET: &str = "INSERT INTO security_events \
     (tenant_id, event, user_id, system_actor, os_user) \
     VALUES ($1, $2, $3, $4, $5)";

const INSERT_AGENT_KEY: &str = "INSERT INTO security_events \
     (tenant_id, event, user_id, system_actor, os_user, agent_key_id) \
     VALUES ($1, $2, $3, $4, $5, $6)";

/// Who ran one of ERPCraft's programs: the program, and the operating-system account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operator {
    program: &'static str,
    os_user: String,
}

impl Operator {
    /// An operator of `program` (a lower snake case word from the code, as for
    /// [`Actor::System`]) running as the account `os_user`, as the program read it. The name is
    /// kept as given but for what a row cannot hold: control characters and white space at the
    /// ends are taken off, it is cut to [`MAX_OS_USER_CHARS`], and one with nothing left is
    /// [`UNKNOWN_OS_USER`].
    ///
    /// # Errors
    /// [`AuditLogError::InvalidSystemActor`] for a `program` that is no such word.
    pub fn new(program: &'static str, os_user: &str) -> Result<Self, AuditLogError> {
        if !is_snake_word(program) {
            return Err(AuditLogError::InvalidSystemActor);
        }
        Ok(Self { program, os_user: clean_os_user(os_user) })
    }

    /// The program, as the row's `system_actor`.
    #[must_use]
    pub fn program(&self) -> &'static str {
        self.program
    }

    /// The account, as the row's `os_user`.
    #[must_use]
    pub fn os_user(&self) -> &str {
        &self.os_user
    }

    /// The actor an [`Entry`] written for this operator names.
    #[must_use]
    pub fn actor(&self) -> Actor {
        Actor::System(self.program)
    }
}

/// `typed` as a row can hold it.
fn clean_os_user(typed: &str) -> String {
    let printable: String = typed.chars().filter(|c| !c.is_control()).collect();
    let kept: String = printable.trim().chars().take(MAX_OS_USER_CHARS).collect();
    if kept.is_empty() { UNKNOWN_OS_USER.to_owned() } else { kept }
}

/// Writes the audit row for `entry`, acted by `operator`, on `conn`: as [`crate::record`], with
/// the operator's account in the row. `entry.actor` must be [`Operator::actor`].
///
/// # Errors
/// [`AuditLogError::InvalidSystemActor`] when `entry` names another actor, and
/// [`AuditLogError::AgentWithoutUser`] when it names an agent key; otherwise as
/// [`crate::record`] (the caller's transaction is then aborted, and must roll back).
pub async fn record_by_operator(
    conn: &mut PgConnection,
    schema: &Schema,
    (entry, operator): (&Entry<'_>, &Operator),
) -> Result<Option<AuditId>, AuditLogError> {
    if entry.actor != operator.actor() {
        return Err(AuditLogError::InvalidSystemActor);
    }
    write_row(conn, schema, (entry, Some(operator.os_user()))).await
}

/// Writes the audit row of the creation of `tenant`, named `name`, by `operator`, on `conn`: a
/// `create` of record type [`TENANT_RECORD_TYPE`] whose record is the tenant itself.
///
/// # Errors
/// [`AuditLogError::Json`] or [`AuditLogError::Database`] (the caller's transaction is then
/// aborted, and must roll back).
pub async fn record_tenant_created(
    conn: &mut PgConnection,
    (tenant, name): (TenantId, &str),
    operator: &Operator,
) -> Result<AuditId, AuditLogError> {
    let id: i64 = sqlx::query_scalar(INSERT_TENANT)
        .bind(tenant.0)
        .bind(TENANT_RECORD_TYPE)
        .bind(name)
        .bind(Operation::Create.as_str())
        .bind(operator.program())
        .bind(operator.os_user())
        .bind(tenant_changes(name)?)
        .fetch_one(conn)
        .await?;
    Ok(AuditId(id))
}

/// What creating a tenant named `name` changed, as the row's JSON: its name, from nothing.
fn tenant_changes(name: &str) -> Result<String, AuditLogError> {
    let named = FieldChange::Value {
        field: TENANT_NAME_FIELD.to_owned(),
        old: Value::Null,
        new: Value::from(name),
    };
    Ok(serde_json::to_string(&Changes { fields: vec![named], ..Changes::default() })?)
}

/// Writes the security event of `operator` setting the password of `user` of `tenant`, on
/// `conn`: a `password_reset` whose actor is the operator's program and account, not a user.
///
/// # Errors
/// [`AuditLogError::Database`] (the caller's transaction is then aborted, and must roll back).
pub async fn record_password_set_by_operator(
    conn: &mut PgConnection,
    (tenant, user): (TenantId, UserId),
    operator: &Operator,
) -> Result<(), AuditLogError> {
    sqlx::query(INSERT_PASSWORD_SET)
        .bind(tenant.0)
        .bind(PASSWORD_RESET)
        .bind(user.0)
        .bind(operator.program())
        .bind(operator.os_user())
        .execute(conn)
        .await?;
    Ok(())
}

/// What an operator did to an agent key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKeyChange {
    /// Made it.
    Created,
    /// Revoked it.
    Revoked,
}

impl AgentKeyChange {
    /// The `event` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "agent_key_created",
            Self::Revoked => "agent_key_revoked",
        }
    }
}

/// An agent key made or revoked, to be written as a security event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentKeyEvent {
    /// The key's tenant.
    pub tenant: TenantId,
    /// The user the key acts as.
    pub user: UserId,
    /// The key, by its id; its text and hash are never in the event.
    pub key: AgentKeyId,
    /// What happened to it.
    pub change: AgentKeyChange,
}

/// Writes the security event of `operator` making or revoking an agent key, on `conn`.
///
/// # Errors
/// [`AuditLogError::Database`] (the caller's transaction is then aborted, and must roll back).
pub async fn record_agent_key_by_operator(
    conn: &mut PgConnection,
    event: &AgentKeyEvent,
    operator: &Operator,
) -> Result<(), AuditLogError> {
    sqlx::query(INSERT_AGENT_KEY)
        .bind(event.tenant.0)
        .bind(event.change.as_str())
        .bind(event.user.0)
        .bind(operator.program())
        .bind(operator.os_user())
        .bind(event.key.0)
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operator_keeps_the_program_and_the_account_as_given() {
        let operator = Operator::new("erpcraft_admin", "EXAMPLE\\ana.example").unwrap();
        assert_eq!(operator.program(), "erpcraft_admin");
        assert_eq!(operator.os_user(), "EXAMPLE\\ana.example");
        assert_eq!(operator.actor(), Actor::System("erpcraft_admin"));
    }

    #[test]
    fn a_program_that_is_no_snake_case_word_is_refused() {
        for program in ["", "erpcraft-admin", "Set Up"] {
            let refused = Operator::new(program, "ana");
            assert!(matches!(refused, Err(AuditLogError::InvalidSystemActor)), "{program}");
        }
    }

    #[test]
    fn an_account_name_loses_what_a_row_cannot_hold() {
        let cleaned = |typed: &str| Operator::new("erpcraft_admin", typed).unwrap().os_user;
        assert_eq!(cleaned("  ana \n"), "ana");
        assert_eq!(cleaned("an\u{7}a\r\nroot"), "anaroot");
        assert_eq!(cleaned("ana example"), "ana example");
        // 256 characters in, the first 255 kept.
        assert_eq!(cleaned(&"é".repeat(256)), "é".repeat(255));
    }

    #[test]
    fn an_account_with_nothing_left_is_unknown() {
        for typed in ["", "   ", "\n", "\u{0}\u{1b}"] {
            let operator = Operator::new("erpcraft_admin", typed).unwrap();
            assert_eq!(operator.os_user(), "unknown", "{typed:?}");
        }
    }

    #[test]
    fn a_new_tenant_changes_its_name_from_nothing() {
        let changes = tenant_changes("Acme Ltd").unwrap();
        let expected =
            r#"{"fields":[{"kind":"value","field":"name","old":null,"new":"Acme Ltd"}],"rows":[]}"#;
        assert_eq!(changes, expected);
    }
}
