// SPDX-License-Identifier: AGPL-3.0-only
//! Idempotency keys in Postgres (`api_idempotency_keys`), claimed and answered inside the
//! write's own transaction:
//!
//! 1. [`claim`] inserts the key's row. A second request with the same key waits on the first's
//!    row (the unique index) until it commits or rolls back. If it committed, the second's
//!    `SERIALIZABLE` insert fails with a serialization failure, and the retry from the start sees
//!    the committed row and replays it; if it rolled back, the second proceeds as the first.
//! 2. The store does the write.
//! 3. [`save`] puts the response on the row, and the transaction commits the write, the key and
//!    the response together.
//!
//! So a key never stands claimed without a response: if anything fails, the whole transaction
//! rolls back, the key with it, and nothing was applied. A failed request's response is
//! therefore not stored; its retry runs again, which is safe because the failure changed nothing.
//! A key whose row has expired is claimed again as new.
//!
//! A stored response keeps what a replay must send again: the status, the envelope's `data`, a
//! create's `Location`, and the record's version for `ETag` (erpcraft-db's
//! `20261222090000_api_idempotency_response_etag.sql`), so a retry learns the version its write
//! left exactly as the first answer told it.
//!
//! The claim and the save are erpcraft-db's functions `api_claim_idempotency_key` and
//! `api_save_idempotency_response`, each one statement, run in the caller's transaction with the
//! locking and serialization of the bare statements: the application role may read the table
//! but not write it, so it can neither move a key's expiry nor overwrite a stored response.

use std::time::Duration;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use erpcraft_api::RecordVersion;
use erpcraft_auth::Principal;
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor};

use super::key::{IdempotencyKey, REQUEST_HASH_BYTES};
use crate::edge::RequestId;
use crate::respond::{ServerError, empty_response, ok_response, set_etag};

/// The header a replayed response carries, set to `true`.
pub const REPLAYED_HEADER: &str = "idempotency-replayed";

/// Inserts the key, or takes it over when its row has expired; true only then. The application
/// role may not write the table itself: erpcraft-db's
/// `20261219090000_api_idempotency_key_functions.sql` gives it this function and [`SAVE`].
const CLAIM: &str = "SELECT api_claim_idempotency_key($1, $2, $3, $4, $5)";

/// The live row of a key someone else claimed first.
const FIND: &str = "SELECT request_hash, response_status, response_body, response_location, \
            response_etag \
       FROM api_idempotency_keys \
      WHERE tenant_id = $1 AND user_id = $2 AND idempotency_key = $3";

/// Whether a key has a live row with a stored response to the same request: what a claim would
/// replay.
const ANSWERED: &str = "SELECT EXISTS (SELECT FROM api_idempotency_keys \
      WHERE tenant_id = $1 AND user_id = $2 AND idempotency_key = $3 AND request_hash = $4 \
        AND expires_at > now() AND response_status IS NOT NULL)";

/// Puts the response on the claimed row, only while it has none; true when it did. The
/// seven-argument form, which keeps the `ETag` too.
const SAVE: &str = "SELECT api_save_idempotency_response($1, $2, $3, $4, $5, $6, $7)";

/// A write's successful response, as answered and as stored for replay.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reply {
    /// The success status.
    pub(crate) status: StatusCode,
    /// The envelope's `data`; `None` for `204 No Content`.
    pub(crate) data: Option<Value>,
    /// The `Location` header of a create.
    pub(crate) location: Option<String>,
    /// The version of the record the answer carries, sent as `ETag`; `None` when it carries no
    /// record (a delete, a password set, an attachment) or was stored before versions were.
    pub(crate) etag: Option<RecordVersion>,
}

impl Reply {
    /// The response, with `request_id` in its envelope, marked if it is a replay.
    pub(crate) fn respond(self, request_id: &RequestId, replayed: bool) -> Response {
        let mut response = match self.data {
            Some(data) => ok_response(self.status, data, request_id),
            None => empty_response(self.status),
        };
        if let Some(version) = &self.etag {
            set_etag(&mut response, version);
        }
        let headers = response.headers_mut();
        let location = self.location.and_then(|location| HeaderValue::try_from(location).ok());
        if let Some(value) = location {
            headers.insert(header::LOCATION, value);
        }
        if replayed {
            headers.insert(REPLAYED_HEADER, HeaderValue::from_static("true"));
        }
        response
    }
}

/// One request's claim on its key.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Claim<'a> {
    /// The keys of one user of one tenant are their own.
    pub(crate) principal: Principal,
    /// The key.
    pub(crate) key: &'a IdempotencyKey,
    /// What the request is.
    pub(crate) hash: [u8; REQUEST_HASH_BYTES],
}

/// What claiming a key found.
#[derive(Debug)]
pub(crate) enum Claimed {
    /// The key is this request's now: do the write.
    Fresh,
    /// The same request was answered before: send this again.
    Replay(Reply),
    /// The key was used for a different request.
    Reused,
}

/// Claims `claim`'s key for `lifetime`, on the write's transaction.
///
/// # Errors
/// [`ServerError::Database`] (a serialization failure among them, which the caller retries),
/// or [`ServerError::Internal`] for a stored row that can't be read back.
pub(crate) async fn claim(
    conn: &mut PgConnection,
    claim: &Claim<'_>,
    lifetime: Duration,
) -> Result<Claimed, ServerError> {
    let lifetime_secs = i64::try_from(lifetime.as_secs()).unwrap_or(i64::MAX);
    let owned: bool = sqlx::query_scalar(CLAIM)
        .bind(claim.principal.tenant_id.0)
        .bind(claim.principal.user_id.0)
        .bind(claim.key.as_str())
        .bind(claim.hash)
        .bind(lifetime_secs)
        .fetch_one(&mut *conn)
        .await
        .map_err(ServerError::Database)?;
    if owned {
        return Ok(Claimed::Fresh);
    }
    let row: Option<StoredRow> = sqlx::query_as(FIND)
        .bind(claim.principal.tenant_id.0)
        .bind(claim.principal.user_id.0)
        .bind(claim.key.as_str())
        .fetch_optional(&mut *conn)
        .await
        .map_err(ServerError::Database)?;
    let (hash, status, body, location, etag) =
        row.ok_or(ServerError::Internal("a conflicting idempotency key has no row"))?;
    if hash.as_slice() != claim.hash.as_slice() {
        return Ok(Claimed::Reused);
    }
    Ok(Claimed::Replay(stored_reply(status, body, (location, etag))?))
}

/// Whether `request`'s key has a live row with a stored response to the same request (the same
/// request hash), read through `on` (a transaction that set the request's tenant, as row-level
/// security requires, such as a pending refusal's) outside any write: a read-only look that changes
/// nothing and decides nothing for the write, whose [`claim`] stays the authority. A route uses
/// it to skip work a replay needs not do (the current password's check, `crate::users`), knowing
/// the claim will replay. A key that answered a different request is not answered for this one:
/// the claim refuses it as reused.
///
/// # Errors
/// [`ServerError::Database`].
pub(crate) async fn is_answered<'conn>(
    on: impl PgExecutor<'conn>,
    request: &Claim<'_>,
) -> Result<bool, ServerError> {
    sqlx::query_scalar(ANSWERED)
        .bind(request.principal.tenant_id.0)
        .bind(request.principal.user_id.0)
        .bind(request.key.as_str())
        .bind(request.hash)
        .fetch_one(on)
        .await
        .map_err(ServerError::Database)
}

/// Stores `reply` on `claim`'s row, on the write's transaction. The row must be unanswered,
/// which it is when this transaction claimed it: the claim holds the row's lock until the
/// transaction ends, so no other transaction can answer it meanwhile.
///
/// # Errors
/// [`ServerError::Database`], [`ServerError::Internal`] for a status that does not fit or a row
/// that is missing or already answered, or [`ServerError::StoredJson`] if the reply can't be
/// written.
pub(crate) async fn save(
    conn: &mut PgConnection,
    claim: &Claim<'_>,
    reply: &Reply,
) -> Result<(), ServerError> {
    let status = i16::try_from(reply.status.as_u16())
        .map_err(|_| ServerError::Internal("a status does not fit in smallint"))?;
    let body = reply.data.as_ref().map(serde_json::to_string).transpose().map_err(|source| {
        ServerError::StoredJson { what: "a response could not be written as JSON", source }
    })?;
    let saved: bool = sqlx::query_scalar(SAVE)
        .bind(claim.principal.tenant_id.0)
        .bind(claim.principal.user_id.0)
        .bind(claim.key.as_str())
        .bind(status)
        .bind(body)
        .bind(reply.location.as_deref())
        .bind(reply.etag.as_ref().map(RecordVersion::to_entity_tag))
        .fetch_one(conn)
        .await
        .map_err(ServerError::Database)?;
    if saved {
        Ok(())
    } else {
        Err(ServerError::Internal("a claimed idempotency key has no unanswered row"))
    }
}

/// A stored key's row: its request hash, and the response's status, body, location and `ETag`.
type StoredRow = (Vec<u8>, Option<i16>, Option<String>, Option<String>, Option<String>);

/// The stored response as a [`Reply`]. A stored `ETag` that is not one strong tag (which the
/// server never stores) is an internal error rather than a replay without it.
fn stored_reply(
    status: Option<i16>,
    body: Option<String>,
    (location, etag): (Option<String>, Option<String>),
) -> Result<Reply, ServerError> {
    let status = status
        .and_then(|status| u16::try_from(status).ok())
        .and_then(|status| StatusCode::from_u16(status).ok())
        .ok_or(ServerError::Internal("a stored idempotent response has no status"))?;
    let data =
        body.map(|text| serde_json::from_str::<Value>(&text)).transpose().map_err(|source| {
            ServerError::StoredJson { what: "a stored idempotent response is not JSON", source }
        })?;
    let etag = etag
        .map(|tag| {
            RecordVersion::from_entity_tag(&tag)
                .ok_or(ServerError::Internal("a stored idempotent response has a bad ETag"))
        })
        .transpose()?;
    Ok(Reply { status, data, location, etag })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_reply_reads_back_as_written() {
        let reply = stored_reply(
            Some(201),
            Some(r#"{"name":"Acme"}"#.to_owned()),
            (Some("/api/v1/companies/Acme".to_owned()), Some("\"1765612345678901\"".to_owned())),
        )
        .unwrap();
        assert_eq!(reply.status, StatusCode::CREATED);
        assert_eq!(reply.data, Some(serde_json::json!({"name": "Acme"})));
        assert_eq!(reply.etag, RecordVersion::new("1765612345678901"));
        assert!(stored_reply(None, None, (None, None)).is_err());
        assert!(stored_reply(Some(204), Some("not json".to_owned()), (None, None)).is_err());
        assert!(stored_reply(Some(204), None, (None, Some("W/\"7\"".to_owned()))).is_err());
        let empty = stored_reply(Some(204), None, (None, None)).unwrap();
        assert_eq!((empty.data, empty.etag), (None, None));
    }

    #[test]
    fn a_replay_is_marked_and_keeps_its_location_and_etag() {
        let reply = Reply {
            status: StatusCode::CREATED,
            data: Some(serde_json::json!({})),
            location: Some("/api/v1/companies/Acme".to_owned()),
            etag: RecordVersion::new("1765612345678901"),
        };
        let response = reply.respond(&RequestId::fresh(), true);
        assert_eq!(response.headers().get(REPLAYED_HEADER).unwrap(), "true");
        assert_eq!(response.headers().get(header::LOCATION).unwrap(), "/api/v1/companies/Acme");
        assert_eq!(response.headers().get(header::ETAG).unwrap(), "\"1765612345678901\"");
    }
}
