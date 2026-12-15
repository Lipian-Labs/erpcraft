// SPDX-License-Identifier: AGPL-3.0-only
//! The audit rows of what the user commands write, each on the transaction that makes the change
//! (so both commit or neither) and each naming the operator: the program and the
//! operating-system account that ran it (`crate::operator`).
//!
//! - `user create`: a `create` of the User record, worked out by erpcraft-audit from the values
//!   the program wrote. The email and the full name are personal fields, so the row says only
//!   that they were set; it holds `enabled`, the user type and the roles by name.
//! - `user disable` and `user enable`: a `change` of `enabled`.
//! - A password set (`user create`, `user reset-password`): no field of the User record changes,
//!   so the audit log has no row for it; a `password_reset` security event says who set it, as
//!   the server writes one for an administrator's reset.
//!
//! Nothing here is handed a password or its hash, so no row can hold one.

use erpcraft_audit::{Entry, Operator, record_by_operator, record_password_set_by_operator};
use erpcraft_auth::user::UserType;
use erpcraft_auth::{TenantId, UserId};
use erpcraft_core::audit::{Event, Record, Values};
use serde_json::Value;
use sqlx::PgConnection;

use crate::error::AdminError;

/// The User record type's name in the schema.
const USER_RECORD_TYPE: &str = "user";
/// The User record's fields the program writes.
const EMAIL_FIELD: &str = "email";
const FULL_NAME_FIELD: &str = "full_name";
const ENABLED_FIELD: &str = "enabled";
const USER_TYPE_FIELD: &str = "user_type";
const ROLES_FIELD: &str = "roles";
/// The one field of a row of `roles`: the role, by name, as the log keeps links.
const ROLE_FIELD: &str = "role";

/// A user `user create` made, as the audit row tells it.
pub(crate) struct CreatedRecord<'input> {
    pub(crate) tenant: TenantId,
    pub(crate) user: UserId,
    /// The email as stored: the record's name.
    pub(crate) email: &'input str,
    pub(crate) full_name: &'input str,
    pub(crate) user_type: UserType,
    /// The roles given, by name, in order.
    pub(crate) roles: &'input [String],
}

/// Writes the audit row of the creation of `created` by `operator`, on `conn`.
///
/// # Errors
/// [`AdminError::Audit`] or [`AdminError::RecordTypes`]; the transaction must roll back.
pub(crate) async fn audit_created(
    conn: &mut PgConnection,
    operator: &Operator,
    created: &CreatedRecord<'_>,
) -> Result<(), AdminError> {
    let roles: Vec<Value> = created.roles.iter().map(|role| role_row(role)).collect();
    let mut values = Values::new();
    values.insert(EMAIL_FIELD.to_owned(), Value::from(created.email));
    values.insert(FULL_NAME_FIELD.to_owned(), Value::from(created.full_name));
    values.insert(ENABLED_FIELD.to_owned(), Value::Bool(true));
    values.insert(USER_TYPE_FIELD.to_owned(), Value::from(created.user_type.as_str()));
    values.insert(ROLES_FIELD.to_owned(), Value::Array(roles));
    let event = Event::Create(Record { name: created.email, values: &values });
    write(conn, operator, ((created.tenant, created.user), event)).await
}

/// One row of the user's `roles` table: the role, by name.
fn role_row(role: &str) -> Value {
    let mut row = Values::new();
    row.insert(ROLE_FIELD.to_owned(), Value::from(role));
    Value::Object(row)
}

/// Writes the audit row of `user` of `tenant`, whose email is `email`, becoming enabled or
/// disabled (`is_enabled` is what they are now) by `operator`, on `conn`.
///
/// # Errors
/// [`AdminError::Audit`] or [`AdminError::RecordTypes`]; the transaction must roll back.
pub(crate) async fn audit_enabled(
    conn: &mut PgConnection,
    operator: &Operator,
    ((tenant, user), email, is_enabled): ((TenantId, UserId), &str, bool),
) -> Result<(), AdminError> {
    let (mut before, mut after) = (Values::new(), Values::new());
    before.insert(ENABLED_FIELD.to_owned(), Value::Bool(!is_enabled));
    after.insert(ENABLED_FIELD.to_owned(), Value::Bool(is_enabled));
    let old = Record { name: email, values: &before };
    let new = Record { name: email, values: &after };
    write(conn, operator, ((tenant, user), Event::Change { old, new })).await
}

/// Writes the security event of `operator` setting the password of `user` of `tenant`, on
/// `conn`.
///
/// # Errors
/// [`AdminError::Audit`]; the transaction must roll back.
pub(crate) async fn audit_password_set(
    conn: &mut PgConnection,
    operator: &Operator,
    (tenant, user): (TenantId, UserId),
) -> Result<(), AdminError> {
    record_password_set_by_operator(conn, (tenant, user), operator).await.map_err(AdminError::Audit)
}

/// Writes the audit row of `event` on `user` of `tenant`, acted by `operator`.
async fn write(
    conn: &mut PgConnection,
    operator: &Operator,
    ((tenant, user), event): ((TenantId, UserId), Event<'_>),
) -> Result<(), AdminError> {
    let schema = erpcraft_core::platform_schema().map_err(AdminError::RecordTypes)?;
    let entry = Entry {
        tenant,
        actor: operator.actor(),
        agent: None,
        record_type: USER_RECORD_TYPE,
        record_id: user.0,
        event,
    };
    record_by_operator(conn, &schema, (&entry, operator)).await.map_err(AdminError::Audit)?;
    Ok(())
}
