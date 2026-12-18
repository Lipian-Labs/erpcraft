// SPDX-License-Identifier: AGPL-3.0-only
//! Who sees a deleted record's event (#49). The record is gone, so its permission can't be read
//! from its table; it is decided on what the delete's audit row kept instead.
//!
//! - **The link ids** (`audit_log.link_ids`, erpcraft-db's
//!   `migrations/20261231090000_audit_log_link_ids.sql`): the deleted record's link fields and
//!   the id each held, written by erpcraft-audit from the record as the store read it before the
//!   delete. With them and the record's id, the user's policy for the record type decides read
//!   in memory (`erpcraft_permissions::Policy::decide`), exactly as it would have decided for
//!   the record just before it was deleted, with the user's permissions as they are now. A user
//!   restricted by user permissions sees the deletes of the records they could read.
//! - **A link the row does not hold** (a personal or sensitive link field, which the audit log
//!   never keeps, or one the record type gained later) is not guessed: a decision that needs it
//!   refuses, so the event is not sent to a user restricted on that link.
//! - **A row written before the column existed** holds no link ids. It goes, as before, only to
//!   users who may read every record of the type, with no user permission narrowing it
//!   (`ListFilter::is_whole_tenant`).
//! - **For a list subscription** the row's `changes` (each open field's last value) are what its
//!   filters are matched against (`super::filter::Remains`).
//!
//! The row is read by its tenant and id in the check's own transaction, which set the tenant.

use erpcraft_auth::Principal;
use erpcraft_core::audit::Changes;
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::PermissionType;
use erpcraft_permissions::{PermissionError, list_filter, load_policy};
use serde_json::{Map, Value};
use sqlx::{Postgres, Transaction};

use super::access::Sight;
use super::error::FeedError;
use super::filter::Remains;
use super::row::FeedRow;
use crate::app::AppState;

/// The delete's audit row: its link ids (NULL before the column existed) and its changes. Run in
/// a transaction that set the tenant `$1`.
const DELETED_ROW: &str = "SELECT link_ids::text, changes::text FROM audit_log \
                            WHERE tenant_id = $1 AND id = $2";

/// The list filter's first parameter: the filter is asked for its whole-tenant answer only.
const FIRST_PARAM: usize = 1;

/// What `principal` may learn of the delete `row` now; with `values`, what its row kept for a
/// list's filters.
///
/// # Errors
/// [`FeedError`] for a check that failed (not a refusal), or a row whose JSON is not the
/// expected.
pub(crate) async fn deleted_sight(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row, values): (Principal, &FeedRow, bool),
) -> Result<Sight, FeedError> {
    let kept: Option<(Option<String>, String)> = sqlx::query_as(DELETED_ROW)
        .bind(principal.tenant_id.0)
        .bind(row.position.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(FeedError::Database)?;
    // The row was read from the audit log, which never loses one: missing, it shows nothing.
    let Some((link_ids, changes)) = kept else { return Ok(Sight::Hidden) };
    let allowed = match link_ids {
        Some(link_ids) => policy_allows(state, tx, (principal, row, &link_ids)).await?,
        None => whole_tenant(state, tx, (principal, row)).await?,
    };
    if !allowed {
        return Ok(Sight::Hidden);
    }
    if !values {
        return Ok(Sight::Deleted(None));
    }
    let changes: Changes = serde_json::from_str(&changes).map_err(FeedError::Changes)?;
    Ok(Sight::Deleted(Some(Remains::of(&changes))))
}

/// Whether `principal`'s policy lets them read the record `row` deleted, as its link ids
/// (`link_ids`, JSON) describe it.
async fn policy_allows(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row, link_ids): (Principal, &FeedRow, &str),
) -> Result<bool, FeedError> {
    let facts = facts_of(row.record_id, link_ids).map_err(FeedError::LinkIds)?;
    let schema = state.records().schema();
    let policy = load_policy(tx, schema, (principal, &row.record_type))
        .await
        .map_err(FeedError::Permission)?;
    match policy.decide(PermissionType::Read, &facts) {
        Ok(()) => Ok(true),
        Err(PermissionError::Refused(_)) => Ok(false),
        Err(error) => Err(FeedError::Permission(error)),
    }
}

/// Whether `principal` may read every record of `row`'s type, with nothing narrowing it: the
/// rule for a delete whose row holds no link ids.
async fn whole_tenant(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row): (Principal, &FeedRow),
) -> Result<bool, FeedError> {
    let schema = state.records().schema();
    match list_filter(tx, schema, (principal, &row.record_type, FIRST_PARAM)).await {
        Ok(filter) => Ok(filter.is_whole_tenant()),
        Err(PermissionError::Refused(_)) => Ok(false),
        Err(error) => Err(FeedError::Permission(error)),
    }
}

/// The facts of the deleted record `record_id` whose link ids `link_ids` holds: each link field
/// with its id, or empty for `null`. A value that is not a whole number is left out, so a
/// decision that needs it refuses.
///
/// # Errors
/// serde's, for text that is not a JSON object.
fn facts_of(record_id: i64, link_ids: &str) -> Result<RecordFacts, serde_json::Error> {
    let links: Map<String, Value> = serde_json::from_str(link_ids)?;
    let mut facts = RecordFacts::stored(record_id);
    for (field, id) in &links {
        match id {
            Value::Null => facts = facts.link(field, None),
            other => {
                if let Some(id) = other.as_i64() {
                    facts = facts.link(field, Some(id));
                }
            }
        }
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_ids_become_the_records_facts_and_odd_values_are_left_out() {
        let facts =
            facts_of(7, r#"{"country": 3, "parent_company": null, "currency": "x"}"#).unwrap();
        assert_eq!(facts.id, Some(7));
        assert_eq!(facts.links.get("country"), Some(&Some(3)));
        assert_eq!(facts.links.get("parent_company"), Some(&None));
        assert_eq!(facts.links.get("currency"), None, "not a whole number: left out");
        assert_eq!(facts.owner, None);
    }

    #[test]
    fn link_ids_that_are_not_an_object_are_an_error() {
        assert!(facts_of(7, "[1, 2]").is_err());
        assert!(facts_of(7, "null").is_err());
    }
}
