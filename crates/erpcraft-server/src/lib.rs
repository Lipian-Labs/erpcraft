// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's HTTP API (#13): every record type's routes from `erpcraft-meta`, sign-in, request
//! ids, idempotent writes, rate limits, health and readiness, over Axum.
//!
//! - [`app`] builds the router from an [`AppState`]: the routes come from
//!   `erpcraft_meta::routes(platform_schema)`, one generic handler per operation, with no code
//!   for any one record type.
//! - Every response body is an `erpcraft_api::Envelope`, errors included, with the request id in
//!   `meta.request_id` and in the `x-request-id` header.
//! - The server keeps no state between requests (`docs/plan.md`, "Deployment and high
//!   availability"): sessions, idempotency keys and rate-limit counters are rows in Postgres, so
//!   any server can answer any request, and a write whose commit was lost is safe to retry with
//!   its idempotency key.
//! - User administration (create, set a password, disable) has routes of its own beside the
//!   record routes, through erpcraft-auth, which the generic record writes can't stand in for.
//! - The change feed (#14) is a WebSocket at `erpcraft_api::CHANGES_PATH`: signed-in users
//!   subscribe to record types or records and are told, as JSON text frames, which records
//!   they may read changed. It reads the audit log, so it keeps no state of its own either.
//! - The UI's generic screens are drawn from the descriptions of record types at
//!   `erpcraft_api::RECORD_TYPES_PATH`: the record types a user has rights on, and one's list and
//!   form views with the user's rights and each field's access.
//! - Attachments are uploaded, listed, downloaded and deleted through erpcraft-files, with
//!   their content in a store every server reaches ([`FilesConfig`]: a shared folder or S3).
//! - Agents are served at `/mcp` (the Model Context Protocol) when [`McpConfig`] switches it on:
//!   nine tools, each of which makes one request to the record or meta routes in-process, under
//!   an agent key and its user's permissions.
//! - A tenant may sign in through its organisation's OpenID Connect provider (erpcraft-oidc),
//!   which needs this server's address and a folder of secrets ([`SignInConfig`]).
//! - A person may turn on two-factor sign-in (#23) with an authenticator app at
//!   `erpcraft_api::TWO_FACTOR_PATH`; the sign-in routes then take a code too. The key the TOTP
//!   secrets come from is a file in the same folder of secrets.
//! - A background job started with the [`AppState`] deletes expired idempotency keys and old
//!   rate-limit windows on an interval ([`CleanupConfig`]), and sweeps attachment content no
//!   row needs any more.
//! - Pages on another origin (a browser running erpcraft-client) may call the API only from the
//!   origins [`CorsConfig`] lists; none by default, and then no CORS header is sent.
//! - The binary (`main.rs`) reads its [`Settings`] from the environment, reads the database URL
//!   with [`database_options`] (which refuses a connection that leaves this machine without
//!   naming its `sslmode`), builds the pool and serves; it never runs migrations.

mod app;
mod attachments;
mod auth;
mod changes;
mod cleanup;
mod config;
mod db;
mod edge;
mod health;
mod idempotency;
mod mcp;
mod meta;
mod rate_limit;
mod records;
mod respond;
mod two_factor;
mod users;

pub use app::{AppState, StartError, app};
pub use auth::TENANT_HEADER;
pub use cleanup::{CleanupError, CleanupReport, run_cleanup};
pub use config::{
    CleanupConfig, Config, ContentStoreConfig, CorsConfig, DEFAULT_LISTEN, DEFAULT_S3_REGION,
    FeedConfig, FilesConfig, InvalidOrigin, InvalidRange, IpRange, McpConfig, PoolSettings,
    RateLimits, RetryPolicy, S3StoreConfig, Settings, SettingsError, SignInConfig,
    TrustedProxies,
};
pub use db::{DatabaseUrlError, connect_lazy, database_options};
pub use idempotency::REPLAYED_HEADER;
