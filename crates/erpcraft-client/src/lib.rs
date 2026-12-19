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
//!     code: None,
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
//!   tenant's name in the tenant header, percent-encoded so any name can be sent.
//! - **Signing in through a provider.** [`Client::sign_in_methods`] says how a tenant signs in;
//!   [`Client::start_provider_sign_in`] starts a sign-in at its OpenID Connect provider with a
//!   [`ProviderSecrets`] (a random code verifier and state), and
//!   [`Client::finish_provider_sign_in`] exchanges the one-time code the browser brought back
//!   for a session, kept as [`Client::sign_in`] keeps one. The listener the browser comes back
//!   to is the program's own.
//! - **Signing in with a directory.** When the tenant's provider is an LDAP directory,
//!   [`Client::directory_sign_in`] sends the directory's user name and password to the server
//!   and keeps the session it answers with; no browser takes part.
//! - **Two-factor sign-in.** [`Client::two_factor_status`], [`Client::set_up_two_factor`],
//!   [`Client::confirm_two_factor`], [`Client::replace_recovery_codes`] and
//!   [`Client::disable_two_factor`] are the signed-in person's own calls: a session's access
//!   token only, never an API key. Their `POST`s carry no idempotency key and are never sent
//!   twice once they may have reached the server (a code works once); a wrong code is
//!   `SECOND_FACTOR_INVALID`, which leaves the session as it was. Confirming ends the person's
//!   other sessions, not this one.
//! - **Records.** Untyped on [`Client`] (records as JSON objects), or typed through
//!   [`Client::records`] for a struct implementing [`ApiRecord`]. A record is named by
//!   [`RecordRef`]: by name (one percent-encoded path segment) or by id.
//! - **Versions.** A read of one record ([`Client::read_versioned`]) and every write that gives
//!   a record back ([`Written::version`]) carry its [`RecordVersion`], from the `ETag`. A
//!   replace, update or delete states the version it expects through a [`WriteTarget`]
//!   (`RecordRef::Name("Acme").expecting(version.as_ref())`), sent as `If-Match`; a record that
//!   changed since comes back as [`ClientError::Api`] with `PRECONDITION_FAILED` (`412`), and
//!   nothing was changed. A record's version does not move when a record it links to is
//!   renamed; its links' ids travel next to their names (`erpcraft_api::LINKS_KEY`), and a
//!   write that sends them back links by id. An untyped [`Record`] keeps them as read; the
//!   typed layer remembers them by version and puts them back on a write that states it; a
//!   link two typed reads at that version gave different ids for refuses the write, with
//!   nothing sent ([`ClientError::AmbiguousLink`]).
//! - **A user's activity.** [`Client::user_activity`] reads what one user did, a page at a time:
//!   the caller's own, or another user's with read on that user's record, with only the rows of
//!   records the caller may read now.
//! - **Attachments.** [`Client::list_attachments`] lists a record's files and
//!   [`Client::attach_file`] attaches one ([`FileUpload`]: its name and raw bytes), as an
//!   idempotent write retried and reported as a record write is; [`Client::read_file`] reads one
//!   file's [`AttachmentInfo`], [`Client::download_file`] its bytes up to a limit the caller
//!   gives ([`DEFAULT_MAX_DOWNLOAD`], the server's default largest upload) as a
//!   [`FileContent`] with its type and name, and [`Client::delete_file`] deletes it. An upload
//!   or delete sent again later with a kept key belongs on a [`BoundClient`], which has the same
//!   calls.
//! - **Bound calls.** [`Client::bound`] gives a [`BoundClient`] whose calls sign and refresh only
//!   with the session the client held then: once a sign-in, sign-out or API key replaced it,
//!   they fail with [`ClientError::SessionChanged`] and send nothing.
//! - **Record type descriptions.** [`Client::record_types`] lists the record types the caller
//!   has any right on and [`Client::record_type`] describes one (list and form views, the
//!   caller's rights, each field's access), for a UI's generic screens.
//! - **Idempotent writes.** Every write sends an idempotency key, made once per call from the
//!   system's random bytes and repeated on each retry; [`Written::replayed`] says when the
//!   server answered from an earlier try. [`ClientError::outcome_unknown`] says when a failed
//!   write may or may not have been applied; every such error carries the write's key, to send
//!   it again ([`Client::with_idempotency_key`]).
//! - **Retries.** Only a failed connection, `503` and `429` are retried, waiting a doubling delay
//!   or the server's `Retry-After` ([`RetryPolicy`]), and none starts past the call's deadline
//!   ([`DEFAULT_MAX_ELAPSED`], ten minutes, by default); each try has a timeout on native targets.
//! - **Change feed.** [`Client::changes`] gives a [`ChangeFeed`] and its [`FeedDriver`], a
//!   future the caller spawns; each [`Subscription`] is a stream of [`FeedEvent`]s (live, which
//!   record changed, or "read again"). Subscribe, wait for [`Subscription::live`], then read the
//!   records. It reconnects and re-authenticates by itself, missing nothing.
//! - **Errors.** [`ClientError`] keeps the server's error (code, message, fields, HTTP status and
//!   request id) apart from transport, decoding and the client's own refusals. An error code
//!   this build does not know (a newer server's) keeps its message, status and request id
//!   ([`ClientError::UnknownCode`]) and reads as no code. A failed refresh says whether it may
//!   have spent the refresh token ([`ClientError::refresh_token_spent`]).

mod activity;
mod attachments;
mod bound;
mod changes;
mod client;
mod credentials;
mod directory;
mod disposition;
mod elapsed;
mod error;
mod key;
mod links;
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod loopback;
mod media;
mod meta;
mod path;
mod provider;
mod records;
mod retry;
mod session;
mod target;
mod transport;
mod two_factor;
mod typed;
mod uncertainty;
mod wire;

pub use attachments::{DEFAULT_MAX_DOWNLOAD, FileContent, FileUpload};
pub use bound::BoundClient;
pub use changes::{ChangeFeed, FeedDriver, FeedEvent, Subscription};
pub use client::Client;
pub use erpcraft_api::{
    ActivityEntry, AttachmentInfo, Change, FeedCursor, Operation, Record, RecordTypeDescription,
    RecordTypeSummary, RecordVersion, RecoveryCodes, Target, TwoFactorCodeRequest, TwoFactorSetup,
    TwoFactorSetupRequest, TwoFactorStatus,
};
pub use error::{ClientError, UnreadCause};
pub use key::IdempotencyKey;
pub use path::RecordRef;
pub use provider::ProviderSecrets;
pub use records::{Page, Written};
pub use retry::{DEFAULT_MAX_ELAPSED, RetryPolicy};
pub use session::Revocation;
pub use target::{Versioned, WriteTarget};
pub use transport::DEFAULT_MAX_BODY;
pub use typed::{ApiRecord, TypedRecords};
