// SPDX-License-Identifier: AGPL-3.0-only
//! The four writing operations, for every record type: create, replace, update and delete.
//!
//! Each runs in one `SERIALIZABLE` transaction that claims the idempotency key, makes the
//! change through the store (which checks permissions and writes the audit row on the same
//! connection), stores the response under the key and commits. A serialization failure or
//! deadlock, from the store or from the commit, runs the whole transaction again after a short,
//! growing, jittered wait, a bounded number of times (`RetryPolicy`).
//!
//! A write the permission check refuses is answered as a missing record when the caller may
//! not read the record either (`super::refusal`), asked in the same transaction.
//!
//! A replace, update or delete may carry `If-Match` (`super::precondition`): the store makes the
//! change only while the record has that version, and a create's, replace's and update's answer
//! carries the version the write left in `ETag`, stored with the answer for replays.
//!
//! Deleting a record deletes its attachment rows with it (a database trigger), which queues
//! their content for erpcraft-files' sweep; after a delete commits, the attachment sweep is
//! handed to a task of its own (`crate::attachments`), outside the transaction: the response
//! does not wait for it, and it never fails the request.

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use erpcraft_api::{Record, RecordVersion};
use erpcraft_meta::Operation;
use erpcraft_records::{RecordError, Stored};
use serde_json::Value;
use sqlx::PgConnection;

use super::context::RecordContext;
use super::location::location;
use super::precondition::expected_version;
use super::read::{scope, success_status};
use super::refusal::refused_write;
use crate::app::AppState;
use crate::db::{begin_serializable, retry_delay};
use crate::idempotency::{
    self, Claim, Claimed, IdempotencyKey, REQUEST_HASH_BYTES, Reply, request_hash,
};
use crate::respond::{ServerError, error_response};

/// `POST` on a collection.
pub(crate) async fn create(
    State(state): State<AppState>,
    context: RecordContext,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    write(&state, &context, Input { operation: Operation::Create, headers, body }).await
}

/// `PUT` on one record.
pub(crate) async fn replace(
    State(state): State<AppState>,
    context: RecordContext,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    write(&state, &context, Input { operation: Operation::Replace, headers, body }).await
}

/// `PATCH` on one record.
pub(crate) async fn update(
    State(state): State<AppState>,
    context: RecordContext,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    write(&state, &context, Input { operation: Operation::Update, headers, body }).await
}

/// `DELETE` on one record.
pub(crate) async fn delete(
    State(state): State<AppState>,
    context: RecordContext,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    write(&state, &context, Input { operation: Operation::Delete, headers, body }).await
}

/// The text of a write's body that is not a JSON object.
const NOT_A_RECORD: &str = "The body must be a JSON object of the record's fields.";

/// A write as it arrived.
struct Input {
    operation: Operation,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
}

/// A write, checked and ready to run as many times as it takes.
struct Plan {
    operation: Operation,
    key: IdempotencyKey,
    hash: [u8; REQUEST_HASH_BYTES],
    body: Option<Record>,
    /// The version `If-Match` names: the record must still have it.
    expected: Option<RecordVersion>,
    status: StatusCode,
}

async fn write(state: &AppState, context: &RecordContext, input: Input) -> Response {
    let operation = input.operation;
    let outcome = match prepare(context, input) {
        Ok(plan) => run(state, context, &plan).await,
        Err(error) => Err(error),
    };
    match outcome {
        Ok((reply, replayed)) => {
            if operation == Operation::Delete && !replayed {
                state.detached_sweeps().after_delete(&context.request_id);
            }
            reply.respond(&context.request_id, replayed)
        }
        Err(error) => error_response(&error, &context.request_id),
    }
}

/// Checks what can be checked before any transaction: the key, `If-Match`, the body, the
/// status. A create names no record yet, so its `If-Match` is not read.
fn prepare(context: &RecordContext, input: Input) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::of_caller(&input.headers, context.agent)?;
    let expected = match input.operation {
        Operation::Create => None,
        _ => expected_version(&input.headers)?,
    };
    let bytes = input.body.map_err(ServerError::BodyRejected)?;
    let body = match input.operation {
        Operation::Delete => None,
        _ => Some(
            serde_json::from_slice::<Record>(&bytes)
                .map_err(|source| ServerError::malformed(NOT_A_RECORD, source))?,
        ),
    };
    let hash = request_hash(context.method.as_str(), &context.path, &bytes);
    let status = success_status(context, input.operation)?;
    Ok(Plan { operation: input.operation, key, hash, body, expected, status })
}

/// Runs the write's transaction until it commits, fails for good, or runs out of retries.
async fn run(
    state: &AppState,
    context: &RecordContext,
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
                    "a write lost a serialization race; running it again"
                );
                tokio::time::sleep(delay).await;
                retry = retry.saturating_add(1);
            }
            outcome => return outcome,
        }
    }
}

/// One run of the write's transaction. Any error drops the transaction, which rolls back the
/// change and the key's claim together.
async fn attempt(
    state: &AppState,
    context: &RecordContext,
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
    let reply = match apply(state, &mut tx, (context, plan)).await {
        // A stale version is answered like a refusal: to a caller who may not read the record
        // it would tell that the record exists, so it is hidden as missing then.
        Err(ServerError::Records(
            refusal @ (RecordError::Refused(_) | RecordError::PreconditionFailed),
        )) => {
            return Err(refused_write(state, &mut tx, (context, refusal)).await);
        }
        outcome => outcome?,
    };
    idempotency::save(&mut tx, &claim, &reply).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok((reply, false))
}

/// The change itself, through the store, on the write's connection.
async fn apply(
    state: &AppState,
    conn: &mut PgConnection,
    (context, plan): (&RecordContext, &Plan),
) -> Result<Reply, ServerError> {
    let records = state.records();
    let scope = scope(context);
    let body = || plan.body.clone().ok_or(ServerError::Internal("a write lost its body"));
    let target = || {
        let key = context.key.as_key().ok_or(ServerError::Internal("an item write lacks its key"));
        key.map(|key| key.expecting(plan.expected.as_ref()))
    };
    let stored = match plan.operation {
        Operation::Create => records.create(conn, scope, body()?).await,
        Operation::Replace => records.replace(conn, scope, (target()?, body()?)).await,
        Operation::Update => records.update(conn, scope, (target()?, body()?)).await,
        Operation::Delete => {
            records.delete(conn, scope, target()?).await.map_err(ServerError::Records)?;
            return Ok(Reply { status: plan.status, data: None, location: None, etag: None });
        }
        Operation::List | Operation::Read => {
            return Err(ServerError::Internal("a read was mounted as a write"));
        }
    }
    .map_err(ServerError::Records)?;
    Ok(written(context, plan, stored))
}

/// The answer to a create, replace or update that stored `stored`: the record, its version as
/// `ETag`, and a create's `Location`.
fn written(context: &RecordContext, plan: &Plan, stored: Stored) -> Reply {
    let location = match plan.operation {
        Operation::Create => location(&context.target, &stored),
        _ => None,
    };
    let Stored { record, version, .. } = stored;
    Reply { status: plan.status, data: Some(Value::Object(record)), location, etag: Some(version) }
}
