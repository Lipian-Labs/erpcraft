// SPDX-License-Identifier: AGPL-3.0-only
//! [`record`]: one audit row for one operation on one record, on the caller's transaction.
//!
//! The caller passes the record as it was and as it is ([`erpcraft_core::audit::Event`]); the
//! diff, the record name the row may keep and the JSON are all worked out here, so no caller can
//! write a sensitive field or a personal value by building the changes itself. The JSON is kept
//! under `erpcraft_core::audit::MAX_CHANGES_BYTES` by leaving out the largest values (marked
//! `omitted`), then whole tables' row changes, never by refusing the row. The database sets
//! the id and the time. A delete's row also keeps the ids of the record's links
//! (`deleted_links`), so the change feed can still decide who may see it.

use erpcraft_auth::{AgentKeyId, TenantId, UserId};
use erpcraft_core::audit::{Diff, Event, MAX_CHANGES_BYTES, encode_within};
use erpcraft_meta::{MAX_IDENTIFIER_LENGTH, Schema};
use sqlx::PgConnection;

use crate::deleted_links::deleted_link_ids;
use crate::error::AuditLogError;

/// Who acted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Actor {
    /// A user of the tenant.
    User(UserId),
    /// ERPCraft itself, named by a lower snake case word that says which part (`migration`,
    /// `seeding`, a background job's name). A name from the code, never from a request.
    System(&'static str),
}

/// An audit row's id within its tenant (`audit_log.id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AuditId(pub i64);

/// One operation on one record, to be written as an audit row.
#[derive(Debug, Clone, Copy)]
pub struct Entry<'a> {
    /// The record's tenant.
    pub tenant: TenantId,
    /// Who acted.
    pub actor: Actor,
    /// The agent key the change came through, if any: only next to [`Actor::User`], the user the
    /// key acts as.
    pub agent: Option<AgentKeyId>,
    /// The record's record type, a standalone one of the schema.
    pub record_type: &'a str,
    /// The record's id.
    pub record_id: i64,
    /// What happened, with the record before and after.
    pub event: Event<'a>,
}

const INSERT: &str = "INSERT INTO audit_log \
     (tenant_id, record_type, record_id, record_name, operation, user_id, system_actor, changes, \
      link_ids, agent_key_id) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9::jsonb, $10) RETURNING id";

/// As [`INSERT`], with the operating-system account `$10` of the operator who acted in place of
/// the agent key, which an operator's row never has.
const INSERT_BY_OPERATOR: &str = "INSERT INTO audit_log \
     (tenant_id, record_type, record_id, record_name, operation, user_id, system_actor, changes, \
      link_ids, os_user) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8::jsonb, $9::jsonb, $10) RETURNING id";

/// Writes the audit row for `entry` on `conn`, and returns its id, or `None` when the event is a
/// change that changed nothing (no row is written). Call it inside the transaction that makes
/// the change, after the change, so the row commits or rolls back with it.
///
/// # Errors
/// [`AuditLogError::Diff`] for a record type the schema lacks or values that are not the
/// record's, [`AuditLogError::InvalidSystemActor`], [`AuditLogError::AgentWithoutUser`],
/// [`AuditLogError::Json`], or [`AuditLogError::Database`] (the caller's transaction is then
/// aborted, and must roll back).
pub async fn record(
    conn: &mut PgConnection,
    schema: &Schema,
    entry: &Entry<'_>,
) -> Result<Option<AuditId>, AuditLogError> {
    write_row(conn, schema, (entry, None)).await
}

/// Writes the audit row for `entry`, with `os_user` in its own column when an operator acted
/// (`operator.rs`). Without one the statement does not name the column at all: the application
/// role may not insert it, not even as NULL. An entry with an agent key must be a user's, so an
/// operator's never has one.
///
/// # Errors
/// As [`record`].
pub(crate) async fn write_row(
    conn: &mut PgConnection,
    schema: &Schema,
    (entry, os_user): (&Entry<'_>, Option<&str>),
) -> Result<Option<AuditId>, AuditLogError> {
    if entry.agent.is_some() && !matches!(entry.actor, Actor::User(_)) {
        return Err(AuditLogError::AgentWithoutUser);
    }
    let diff = Diff::new(schema, entry.record_type)?;
    let Some(changes) = diff.changes(&entry.event)? else {
        return Ok(None);
    };
    let (user_id, system_actor) = actor_columns(entry.actor)?;
    let changes = encode_within(changes, MAX_CHANGES_BYTES)?;
    let link_ids = deleted_link_ids(diff.record_type(), &entry.event);
    let statement = if os_user.is_some() { INSERT_BY_OPERATOR } else { INSERT };
    let row = sqlx::query_scalar(statement)
        .bind(entry.tenant.0)
        .bind(entry.record_type)
        .bind(entry.record_id)
        .bind(diff.record_name(&entry.event))
        .bind(entry.event.operation().as_str())
        .bind(user_id)
        .bind(system_actor)
        .bind(changes)
        .bind(link_ids);
    let row = match os_user {
        Some(os_user) => row.bind(os_user),
        None => row.bind(entry.agent.map(|key| key.0)),
    };
    let id: i64 = row.fetch_one(conn).await?;
    Ok(Some(AuditId(id)))
}

/// The `user_id` and `system_actor` columns for `actor`: exactly one is set.
fn actor_columns(actor: Actor) -> Result<(Option<i64>, Option<&'static str>), AuditLogError> {
    match actor {
        Actor::User(user) => Ok((Some(user.0), None)),
        Actor::System(name) if is_snake_word(name) => Ok((None, Some(name))),
        Actor::System(_) => Err(AuditLogError::InvalidSystemActor),
    }
}

/// `true` for a lower snake case word of at most 63 characters, the table's own check.
pub(crate) fn is_snake_word(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_IDENTIFIER_LENGTH
        && chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_actor_is_one_lower_snake_case_word() {
        for good in ["migration", "seeding", "nightly_job_2"] {
            assert!(is_snake_word(good), "{good}");
        }
        let too_long = "a".repeat(64);
        for bad in ["", "Migration", "2nd_job", "job-name", "a job", too_long.as_str()] {
            assert!(!is_snake_word(bad), "{bad}");
        }
    }

    #[test]
    fn exactly_one_actor_column_is_set() {
        assert_eq!(actor_columns(Actor::User(UserId(7))).unwrap(), (Some(7), None));
        assert_eq!(actor_columns(Actor::System("seeding")).unwrap(), (None, Some("seeding")));
        assert!(matches!(
            actor_columns(Actor::System("Bad Actor")),
            Err(AuditLogError::InvalidSystemActor)
        ));
    }
}
