// SPDX-License-Identifier: AGPL-3.0-only
//! A typed client for ERPCraft's HTTP API (#13), for native programs and the browser
//! (`wasm32-unknown-unknown`).
//!
//! ```no_run
//! # async fn example() -> Result<(), erpcraft_client::ClientError> {
//! use erpcraft_api::{ListQuery, SignInRequest};
//! use erpcraft_client::{Client, RecordRef};
//!
//! let client = Client::new("https://erp.example")?;
//! let request = SignInRequest {
//!     tenant: "acme".to_owned(),
//!     email: "ada@example.com".to_owned(),
//!     password: "correct horse".to_owned(),
//! };
//! client.sign_in(request).await?;
//! let page = client.list("companies", &ListQuery::default()).await?;
//! let company = client.read("companies", RecordRef::Name("Acme Ltd")).await?;
//! # drop((page, company));
//! # Ok(())
//! # }
//! ```
//!
//! - **Credentials.** [`Client::sign_in`] keeps the session's tokens and the tenant it names;
//!   [`Client::refresh`] exchanges them, [`Client::sign_out`] ends them. [`Client::with_api_key`]
//!   signs with an API key instead. Every signed call carries `Authorization: Bearer …` and the
//!   tenant's name in the tenant header.
//! - **Records.** Untyped on [`Client`] (records as JSON objects), or typed through
//!   [`Client::records`] for a struct implementing [`ApiRecord`]. A record is named by
//!   [`RecordRef`]: by name (one percent-encoded path segment) or by id.
//! - **Record type descriptions.** [`Client::record_types`] lists the record types the caller
//!   has any right on and [`Client::record_type`] describes one (list and form views, the
//!   caller's rights, each field's access), for a UI's generic screens.
//! - **Idempotent writes.** Every write sends an idempotency key, made once per call from the
//!   system's random bytes and repeated on each retry; [`Written::replayed`] says when the
//!   server answered from an earlier try.
//! - **Retries.** Only a failed connection, `503` and `429` are retried, waiting a doubling delay
//!   or the server's `Retry-After` ([`RetryPolicy`]), and none starts past the call's deadline
//!   ([`DEFAULT_MAX_ELAPSED`], ten minutes, by default); each try has a timeout on native targets.
//! - **Change feed.** [`Client::changes`] gives a [`ChangeFeed`] and its [`FeedDriver`], a
//!   future the caller spawns; each [`Subscription`] is a stream of [`FeedEvent`]s (live, which
//!   record changed, or "read again"). Subscribe, wait for [`Subscription::live`], then read the
//!   records. It reconnects and re-authenticates by itself, missing nothing.
//! - **Errors.** [`ClientError`] keeps the server's error (code, message, fields, HTTP status and
//!   request id) apart from transport, decoding and the client's own refusals.

mod changes;
mod client;
mod credentials;
mod elapsed;
mod error;
mod key;
mod meta;
mod path;
mod records;
mod retry;
mod session;
mod transport;
mod typed;
mod wire;

pub use changes::{ChangeFeed, FeedDriver, FeedEvent, Subscription};
pub use client::Client;
pub use erpcraft_api::{
    Change, FeedCursor, Operation, Record, RecordTypeDescription, RecordTypeSummary, Target,
};
pub use error::{ClientError, UnreadCause};
pub use key::IdempotencyKey;
pub use path::RecordRef;
pub use records::{Page, Written};
pub use retry::{DEFAULT_MAX_ELAPSED, RetryPolicy};
pub use session::Revocation;
pub use transport::DEFAULT_MAX_BODY;
pub use typed::{ApiRecord, TypedRecords};
