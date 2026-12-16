// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's permission checks, each through erpcraft-permissions (or erpcraft-records, for a
//! single record type's record) in a read-only transaction for the principal's tenant, as the
//! record routes read, so the feed decides exactly as they do. Under row-level security (#21) a
//! check with no tenant set would see nothing.
//!
//! - Subscribing to a record type needs read on the type, as a list does (`allow_type` in
//!   erpcraft-records: `RecordNeeded` counts as allowed, since every event is checked again).
//!   Subscribing to one record needs read on that record; a refusal reads as a missing record.
//! - Each event is checked when it is sent: may the user read that record now? A deleted
//!   record can't be checked, so its event goes only to users who may read every record of the
//!   type, with no user permission narrowing it.

use erpcraft_auth::Principal;
use erpcraft_core::permissions::Refusal;
use erpcraft_meta::PermissionType;
use erpcraft_permissions::{PermissionError, RecordKey, Request, Subject, authorize, list_filter};
use erpcraft_records::{Key, RecordError, Scope};
use sqlx::{Postgres, Transaction};

use super::error::FeedError;
use super::row::FeedRow;
use super::targets::Watch;
use crate::app::AppState;
use crate::db::begin_read_only;

/// The answer to a subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubscribeAnswer {
    /// The user may watch it.
    Allowed,
    /// The user may not read the record type.
    Forbidden,
    /// The record does not exist, or the user may not read it (told apart only in the log).
    Missing,
}

/// May `principal` subscribe to `watch`?
///
/// # Errors
/// [`FeedError::Database`] or [`FeedError::Permission`] for a check that failed (not a
/// refusal).
pub(crate) async fn may_subscribe(
    state: &AppState,
    principal: Principal,
    watch: &Watch,
) -> Result<SubscribeAnswer, FeedError> {
    let subject = match watch.record_id {
        Some(id) => Subject::Stored(RecordKey::Id(id)),
        None => Subject::RecordType,
    };
    let request = Request {
        principal,
        record_type: &watch.record_type,
        operation: PermissionType::Read,
        subject,
    };
    let mut tx = begin_for(state, principal).await?;
    let answer = authorize(&mut tx, state.records().schema(), &request).await;
    tx.commit().await.map_err(FeedError::Database)?;
    match (answer, watch.record_id) {
        (Ok(()) | Err(PermissionError::Refused(Refusal::RecordNeeded)), None) => {
            Ok(SubscribeAnswer::Allowed)
        }
        (Err(PermissionError::Refused(_) | PermissionError::NotFound), None) => {
            Ok(SubscribeAnswer::Forbidden)
        }
        (Ok(()), Some(_)) => Ok(SubscribeAnswer::Allowed),
        (Err(PermissionError::Refused(_) | PermissionError::NotFound), Some(_)) => {
            Ok(SubscribeAnswer::Missing)
        }
        (Err(error), _) => Err(FeedError::Permission(error)),
    }
}

/// May `principal` see the event of `row` now?
///
/// # Errors
/// [`FeedError`] for a check that failed (not a refusal).
pub(crate) async fn may_see(
    state: &AppState,
    principal: Principal,
    (row, single): (&FeedRow, bool),
) -> Result<bool, FeedError> {
    let mut tx = begin_for(state, principal).await?;
    let visible = check_visible(state, &mut tx, (principal, row, single)).await;
    tx.commit().await.map_err(FeedError::Database)?;
    visible
}

/// A read-only transaction for `principal`'s tenant.
async fn begin_for(
    state: &AppState,
    principal: Principal,
) -> Result<Transaction<'static, Postgres>, FeedError> {
    begin_read_only(state.pool(), principal.tenant_id).await.map_err(FeedError::Database)
}

/// [`may_see`]'s check, in `tx`.
async fn check_visible(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row, single): (Principal, &FeedRow, bool),
) -> Result<bool, FeedError> {
    let schema = state.records().schema();
    if single {
        let scope = Scope { principal, agent: None, record_type: &row.record_type };
        return match state.records().read(tx, scope, Key::Single).await {
            Ok(_) => Ok(true),
            Err(RecordError::Refused(_) | RecordError::NotFound) => Ok(false),
            Err(error) => Err(FeedError::Records(error)),
        };
    }
    if row.operation == erpcraft_api::Operation::Delete {
        let listed = list_filter(tx, schema, (principal, &row.record_type, 1)).await;
        return match listed {
            Ok(filter) => Ok(filter.is_whole_tenant()),
            Err(PermissionError::Refused(_)) => Ok(false),
            Err(error) => Err(FeedError::Permission(error)),
        };
    }
    let request = Request {
        principal,
        record_type: &row.record_type,
        operation: PermissionType::Read,
        subject: Subject::Stored(RecordKey::Id(row.record_id)),
    };
    match authorize(tx, schema, &request).await {
        Ok(()) => Ok(true),
        Err(PermissionError::Refused(_) | PermissionError::NotFound) => Ok(false),
        Err(error) => Err(FeedError::Permission(error)),
    }
}
