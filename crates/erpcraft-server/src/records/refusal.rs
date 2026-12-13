// SPDX-License-Identifier: AGPL-3.0-only
//! A write the permission check refused, answered so that it never tells the caller a record
//! exists that they may not read: a write to a record the caller may not read is answered as a
//! write to a missing one (404 `NOT_FOUND`, as a read of it is); a write refused to a caller
//! who may read the record stays a refusal (403 `FORBIDDEN`). A create names no record, so its
//! refusal is always 403. A stale version (`If-Match` naming another version) goes the same
//! way: a caller with Write or Delete but without Read on the record is told it is missing (404),
//! as for a refusal it may not see, and one who may read it gets `412 PRECONDITION_FAILED`.
//!
//! Whether the caller may read is asked by reading the record through the store, on the
//! write's own connection, inside its transaction: the same snapshot the refused write saw, so
//! no other transaction's change can come between the two answers. It runs only on the refusal
//! path, and the transaction is rolled back afterwards like any failed write's. A read that
//! fails for another reason (the database, a lost serialization race) is returned instead, so
//! the write is retried or answered as that failure.

use erpcraft_records::RecordError;
use sqlx::PgConnection;

use super::context::RecordContext;
use super::read::scope;
use crate::app::AppState;
use crate::respond::ServerError;

/// What the client is told about `refusal`, the store's refusal of the context's write (a
/// permission refusal or a stale version).
pub(crate) async fn refused_write(
    state: &AppState,
    conn: &mut PgConnection,
    (context, refusal): (&RecordContext, RecordError),
) -> ServerError {
    let Some(key) = context.key.as_key() else {
        return ServerError::Records(refusal);
    };
    match state.records().read(conn, scope(context), key).await {
        Ok(_) => ServerError::Records(refusal),
        Err(RecordError::Refused(_) | RecordError::NotFound) => ServerError::Hidden(refusal),
        Err(other) => ServerError::Records(other),
    }
}
