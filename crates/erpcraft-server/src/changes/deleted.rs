// SPDX-License-Identifier: AGPL-3.0-only
//! Who sees a deleted record's event. The record is gone, so its permission can't be read from
//! its table.
//!
//! - **Who:** users who may read every record of the type, with no user permission or owner
//!   rule narrowing it (`ListFilter::is_whole_tenant`).
//! - **For a list subscription** (#49) the delete's audit row's `changes` (each open field's last
//!   value) are what its filters are matched against (`super::filter::Remains`). The row is read
//!   by its tenant and id in the check's own transaction, which set the tenant.

use erpcraft_auth::Principal;
use erpcraft_core::audit::Changes;
use erpcraft_permissions::{PermissionError, list_filter};
use sqlx::{Postgres, Transaction};

use super::access::Sight;
use super::error::FeedError;
use super::filter::Remains;
use super::row::FeedRow;
use crate::app::AppState;

/// The delete's audit row's changes. Run in a transaction that set the tenant `$1`.
const DELETED_CHANGES: &str = "SELECT changes::text FROM audit_log \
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
    if !whole_tenant(state, tx, (principal, row)).await? {
        return Ok(Sight::Hidden);
    }
    if !values {
        return Ok(Sight::Deleted(None));
    }
    let kept: Option<String> = sqlx::query_scalar(DELETED_CHANGES)
        .bind(principal.tenant_id.0)
        .bind(row.position.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(FeedError::Database)?;
    // The row was read from the audit log, which never loses one: missing, it shows nothing.
    let Some(changes) = kept else { return Ok(Sight::Hidden) };
    let changes: Changes = serde_json::from_str(&changes).map_err(FeedError::Changes)?;
    Ok(Sight::Deleted(Some(Remains::of(&changes))))
}

/// Whether `principal` may read every record of `row`'s type, with nothing narrowing it.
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
