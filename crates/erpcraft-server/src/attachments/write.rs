// SPDX-License-Identifier: AGPL-3.0-only
//! The write pipeline of the attachment routes, the record writes' own (`crate::records`,
//! `write.rs`): one `SERIALIZABLE` transaction claims the idempotency key, makes the change
//! through erpcraft-files with the same transaction (an upload's row, its content stored before
//! the commit; a delete's row), stores the response under the key and commits. A serialization
//! failure or deadlock, from any of them or from the commit, runs the whole transaction again
//! after a short, growing, jittered wait, a bounded number of times (`RetryPolicy`). A retry
//! with the same key and request replays the stored response.
//!
//! After a delete commits (not after a replay, which changed nothing), the content no row needs
//! any more is swept by a task of its own, outside the transaction, which the response does not
//! wait for (`super::sweep`).
//!
//! The retry loop ([`run`]) is the twin of `crate::records`' and `crate::users`' `write.rs`
//! `run`: a change to one is made to all.

use axum::http::StatusCode;
use axum::response::Response;
use sqlx::{Postgres, Transaction};

use super::context::FileContext;
use super::remove::delete_file;
use super::upload::{UploadPlan, upload_file};
use crate::app::AppState;
use crate::db::{begin_serializable, retry_delay};
use crate::idempotency::{self, Claim, Claimed, IdempotencyKey, REQUEST_HASH_BYTES, Reply};
use crate::respond::{ServerError, error_response};

/// What an attachment route changes.
pub(crate) enum Change {
    /// Attach a file to a record.
    Upload(UploadPlan),
    /// Delete the file with this id.
    Delete {
        /// The file's id, as the path gives it.
        id: i64,
    },
}

/// An attachment write, checked and ready to run as many times as it takes.
pub(crate) struct Plan {
    /// The request's idempotency key.
    pub(crate) key: IdempotencyKey,
    /// What the request is, for telling a retry from another request under the same key: for
    /// an upload, the method, path and query, and the SHA-256 of the body.
    pub(crate) hash: [u8; REQUEST_HASH_BYTES],
    /// The change.
    pub(crate) change: Change,
}

/// The response to an attachment write: the stored or replayed reply, or the error; a delete
/// that committed is followed by the sweep.
pub(crate) async fn respond(
    state: &AppState,
    context: &FileContext,
    plan: Result<Plan, ServerError>,
) -> Response {
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => return error_response(&error, &context.request_id),
    };
    match run(state, context, &plan).await {
        Ok((reply, replayed)) => {
            if !replayed && matches!(plan.change, Change::Delete { .. }) {
                state.detached_sweeps().after_delete(&context.request_id);
            }
            reply.respond(&context.request_id, replayed)
        }
        Err(error) => error_response(&error, &context.request_id),
    }
}

/// An empty `204 No Content`, the reply of a delete.
pub(crate) fn no_content() -> Reply {
    Reply { status: StatusCode::NO_CONTENT, data: None, location: None, etag: None }
}

/// Runs the write's transaction until it commits, fails for good, or runs out of retries.
async fn run(
    state: &AppState,
    context: &FileContext,
    plan: &Plan,
) -> Result<(Reply, bool), ServerError> {
    let mut retry: u32 = 0;
    loop {
        match attempt(state, context, plan).await {
            Err(error) if error.is_serialization_failure() => {
                let Some(delay) = retry_delay(&state.config().retry, retry) else {
                    return Err(ServerError::Busy(Box::new(error)));
                };
                tracing::debug!(
                    request_id = %context.request_id.as_str(),
                    retry,
                    "an attachment write lost a serialization race; running it again"
                );
                tokio::time::sleep(delay).await;
                retry = retry.saturating_add(1);
            }
            outcome => return outcome,
        }
    }
}

/// One run of the write's transaction. Any error drops the transaction, which rolls back the
/// change and the key's claim together (an upload's content, stored before the commit, stays in
/// the store unnamed, which erpcraft-files allows: a later upload of it reuses it).
async fn attempt(
    state: &AppState,
    context: &FileContext,
    plan: &Plan,
) -> Result<(Reply, bool), ServerError> {
    let claim = Claim { principal: context.principal, key: &plan.key, hash: plan.hash };
    let lifetime = state.config().effective_idempotency_lifetime();
    let mut tx = begin_serializable(state.pool(), context.principal.tenant_id)
        .await
        .map_err(ServerError::Database)?;
    match idempotency::claim(&mut tx, &claim, lifetime).await? {
        Claimed::Fresh => {}
        Claimed::Replay(reply) => {
            tx.commit().await.map_err(ServerError::Database)?;
            return Ok((reply, true));
        }
        Claimed::Reused => return Err(ServerError::IdempotencyKeyReused),
    }
    let reply = apply(state, &mut tx, (context, &plan.change)).await?;
    idempotency::save(&mut tx, &claim, &reply).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok((reply, false))
}

/// The change itself, in the write's transaction.
async fn apply(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (context, change): (&FileContext, &Change),
) -> Result<Reply, ServerError> {
    let principal = context.principal;
    match change {
        Change::Upload(plan) => upload_file(state, tx, (principal, plan)).await,
        Change::Delete { id } => delete_file(state, tx, (principal, *id)).await,
    }
}
