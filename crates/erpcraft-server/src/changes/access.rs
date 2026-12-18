// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's permission checks, each through erpcraft-permissions (or erpcraft-records, for a
//! single record type's record) in a read-only transaction for the principal's tenant, as the
//! record routes read, so the feed decides exactly as they do. Under row-level security (#21) a
//! check with no tenant set would see nothing.
//!
//! - Subscribing to a record type, or to a list of it, needs read on the type, as a list does
//!   (`allow_type` in erpcraft-records: `RecordNeeded` counts as allowed, since every event is
//!   checked again).
//!   Subscribing to one record needs read on that record; a refusal reads as a missing record.
//! - Each event is checked when it is sent: may the user read that record now? For a list
//!   subscription the record is read through the record store, which decides the same and
//!   gives the values its filters are matched against (`super::filter`).
//! - A deleted record can't be read; `super::deleted` decides who sees its event.

use erpcraft_api::{Operation, Record};
use erpcraft_auth::Principal;
use erpcraft_core::permissions::Refusal;
use erpcraft_meta::PermissionType;
use erpcraft_permissions::{PermissionError, RecordKey, Request, Subject, authorize};
use erpcraft_records::{Key, RecordError, Scope};
use sqlx::{Postgres, Transaction};

use super::deleted::deleted_sight;
use super::error::FeedError;
use super::filter::Remains;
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

/// What a user may learn of one row now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sight {
    /// Nothing: they may not read the record, or it is gone.
    Hidden,
    /// They may read the record; its values, as they would read it, when they were asked for.
    Readable(Option<Record>),
    /// They may see that the record was deleted; what its audit row kept, when it was asked for.
    Deleted(Option<Remains>),
}

/// What a row's check needs to know of the subscriptions it is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Needs {
    /// They watch a single record type.
    pub(crate) single: bool,
    /// One of them has filters, so the record's values are wanted.
    pub(crate) values: bool,
}

/// What `principal` may learn of `row` now.
///
/// # Errors
/// [`FeedError`] for a check that failed (not a refusal).
pub(crate) async fn sight(
    state: &AppState,
    principal: Principal,
    (row, needs): (&FeedRow, Needs),
) -> Result<Sight, FeedError> {
    let mut tx = begin_for(state, principal).await?;
    let sight = check_sight(state, &mut tx, (principal, row, needs)).await;
    tx.commit().await.map_err(FeedError::Database)?;
    sight
}

/// A read-only transaction for `principal`'s tenant.
async fn begin_for(
    state: &AppState,
    principal: Principal,
) -> Result<Transaction<'static, Postgres>, FeedError> {
    begin_read_only(state.pool(), principal.tenant_id).await.map_err(FeedError::Database)
}

/// [`sight`]'s check, in `tx`.
async fn check_sight(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row, needs): (Principal, &FeedRow, Needs),
) -> Result<Sight, FeedError> {
    if needs.single {
        return read_record(state, tx, (principal, row, Key::Single)).await;
    }
    if row.operation == Operation::Delete {
        return deleted_sight(state, tx, (principal, row, needs.values)).await;
    }
    if needs.values {
        return read_record(state, tx, (principal, row, Key::Id(row.record_id))).await;
    }
    let request = Request {
        principal,
        record_type: &row.record_type,
        operation: PermissionType::Read,
        subject: Subject::Stored(RecordKey::Id(row.record_id)),
    };
    match authorize(tx, state.records().schema(), &request).await {
        Ok(()) => Ok(Sight::Readable(None)),
        Err(PermissionError::Refused(_) | PermissionError::NotFound) => Ok(Sight::Hidden),
        Err(error) => Err(FeedError::Permission(error)),
    }
}

/// The record `key` names, read through the record store as the user would read it: its values,
/// or hidden when the store refuses it or it is gone.
async fn read_record(
    state: &AppState,
    tx: &mut Transaction<'static, Postgres>,
    (principal, row, key): (Principal, &FeedRow, Key<'_>),
) -> Result<Sight, FeedError> {
    let scope = Scope { principal, agent: None, record_type: &row.record_type };
    match state.records().read(tx, scope, key).await {
        Ok(stored) => Ok(Sight::Readable(Some(stored.record))),
        Err(RecordError::Refused(_) | RecordError::NotFound) => Ok(Sight::Hidden),
        Err(error) => Err(FeedError::Records(error)),
    }
}
