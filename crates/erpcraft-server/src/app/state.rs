// SPDX-License-Identifier: AGPL-3.0-only
//! [`AppState`]: what every handler shares. Nothing in it changes after start: the pool, the
//! sign-in service, the client of the sign-in providers, the client of the directories and the
//! places for its requests, the record store, the route table, the
//! configuration, the attachment service (when a content store is configured), the change feed
//! (whose reader it starts) and the clean-up job (which it starts). Everything a request changes
//! lives in Postgres, or in the content store every server shares. The providers' published
//! documents and keys are only remembered, for an hour: a server without them fetches them.

use std::sync::Arc;

use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_auth::{AuthError, AuthService};
use erpcraft_directory::DirectoryClient;
use erpcraft_files::{ObjectContentStore, StorageError};
use erpcraft_meta::MetaError;
use erpcraft_oidc::{OidcClient, OidcError};
use erpcraft_records::Records;
use sqlx::postgres::PgPool;
use thiserror::Error;
use tokio::runtime::TryCurrentError;

use crate::attachments::{Attachments, DetachedSweeps, attachment_service, open_content_store};
use crate::auth::DirectoryGate;
use crate::changes::ChangeFeed;
use crate::cleanup::{CleanupError, CleanupJob, CleanupReport, run_cleanup};
use crate::config::Config;
use crate::records::RouteTable;

/// Why the app could not be built.
#[derive(Debug, Error)]
pub enum StartError {
    /// The sign-in service could not start (its dummy password hash failed).
    #[error("the sign-in service could not start")]
    Auth(#[source] AuthError),
    /// The platform schema or its routes were refused.
    #[error("the platform schema was refused")]
    Schema(#[source] MetaError),
    /// A route of the schema can't be mounted: it shares its path and method with another, or
    /// its path or status is not one Axum can serve. The text names the route.
    #[error("the route {0} can't be mounted")]
    BadRoute(String),
    /// The state was built outside a Tokio runtime, so the change feed's reader and the
    /// clean-up job can't start.
    #[error("the change feed and the clean-up job need a Tokio runtime to start in")]
    NoRuntime(#[source] TryCurrentError),
    /// The configured content store could not be opened (its folder can't be created, or the
    /// S3 settings are refused). The message names no path, bucket or key.
    #[error("the attachments' content store could not be opened")]
    Files(#[source] StorageError),
    /// The client of the sign-in providers could not be made.
    #[error("the client of the sign-in providers could not be made")]
    Oidc(#[source] OidcError),
}

/// What every handler shares; cheap to clone.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    pool: PgPool,
    auth: AuthService,
    oidc: OidcClient,
    directory: DirectoryClient,
    directory_gate: DirectoryGate,
    clock: Arc<dyn Clock>,
    records: Records,
    routes: RouteTable,
    config: Config,
    attachments: Option<Arc<Attachments>>,
    sweeps: DetachedSweeps,
    feed: ChangeFeed,
    cleanup: CleanupJob,
}

impl AppState {
    /// The state for `pool`, with the system clock, the platform schema and `config`.
    ///
    /// Opens the content store `config.files` names, and starts the change feed's reader and the
    /// clean-up job on the current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start, the schema's routes are refused, the
    /// content store can't be opened, or there is no Tokio runtime.
    pub fn new(pool: PgPool, config: Config) -> Result<Self, StartError> {
        Self::with_clock(pool, Arc::new(SystemClock), config)
    }

    /// The state for `pool` reading the time from `clock` (a test's fake one), the platform
    /// schema and `config`. The sign-in service gets the same clock, and the server measures a
    /// sign-in lock's `Retry-After` against it, so the two never disagree. Opens the content
    /// store `config.files` names (none leaves attachments off), and starts the change feed's
    /// reader and the clean-up job on the current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start, the schema's routes are refused, the
    /// content store can't be opened, or there is no Tokio runtime.
    pub fn with_clock(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        config: Config,
    ) -> Result<Self, StartError> {
        let store = open_content_store(&config.files)?;
        Self::start(pool, clock, (config, store))
    }

    /// The state for `pool` with the system clock, the platform schema and `config`, storing
    /// attachments' content in `store` instead of the store `config.files` names (a test's
    /// in-memory one, or a store an embedding program built itself); `config.files`' upload
    /// limit still applies.
    ///
    /// # Errors
    /// As [`AppState::new`].
    pub fn with_content_store(
        pool: PgPool,
        config: Config,
        store: ObjectContentStore,
    ) -> Result<Self, StartError> {
        Self::start(pool, Arc::new(SystemClock), (config, Some(store)))
    }

    /// Builds the state, the attachment service over `store` when there is one.
    fn start(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        (config, store): (Config, Option<ObjectContentStore>),
    ) -> Result<Self, StartError> {
        let auth = AuthService::new(pool.clone(), Arc::clone(&clock)).map_err(StartError::Auth)?;
        let oidc = OidcClient::new().map_err(StartError::Oidc)?;
        let schema = Arc::new(erpcraft_core::platform_schema().map_err(StartError::Schema)?);
        let routes = RouteTable::build(&schema)?;
        let attachments = store.map(|store| Arc::new(attachment_service(store, &schema, &config)));
        let feed = ChangeFeed::start(pool.clone(), &schema, &config.change_feed)?;
        let sweeps = DetachedSweeps::new(pool.clone(), attachments.clone(), config.files.sweep);
        let cleanup = CleanupJob::start(pool.clone(), &config.cleanup, sweeps.clone())?;
        let records = Records::new(schema);
        let inner = Inner {
            pool,
            auth,
            oidc,
            directory: DirectoryClient::new(),
            directory_gate: DirectoryGate::new(),
            clock,
            records,
            routes,
            config,
            attachments,
            sweeps,
            feed,
            cleanup,
        };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// Asks the clean-up job (expired idempotency keys, old rate-limit windows) and every
    /// attachment sweep to stop, and returns at once: it does not wait for them to end. A run in
    /// progress finishes the statement it is in, a sweep the content it is sweeping, nothing
    /// more starts (a sweep asked for later stops before its first content), and the job's task
    /// then ends. Call it when the server starts shutting down; the job also ends when the state
    /// is dropped or the pool closed. Wait for the sweeps with
    /// [`AppState::attachment_sweeps_settled`].
    pub fn stop_cleanup(&self) {
        self.inner.sweeps.stop();
        self.inner.cleanup.stop();
    }

    /// Asks the clean-up job to stop, as [`AppState::stop_cleanup`], and waits until its task
    /// has ended: a run in progress finishes the statement it is in or, in the attachment sweep,
    /// the content it is sweeping. Call it at shutdown, after the requests have drained, and then
    /// [`AppState::attachment_sweeps_settled`] for the sweep passes still running or owed, so
    /// that no pass is cut off in the middle of a removal when the runtime ends.
    pub async fn stop_cleanup_and_wait(&self) {
        self.inner.sweeps.stop();
        self.inner.cleanup.stop_and_wait().await;
    }

    /// Runs one clean-up now, as the background job runs it on its interval: the expired keys
    /// and old rate-limit windows ([`run_cleanup`] with this state's pool and configuration),
    /// then, when a content store is configured and the clean-up succeeded, the attachment sweep
    /// (whose failures are logged at WARN, not returned): a full pass through the app state's
    /// single-flight sweeps, which this waits for. It joins a full pass already running (a retry
    /// while one runs waits for that one) or is owed one after a shorter pass, never starting a
    /// second at once. The pass runs on a task of its own: a caller that times this out or drops
    /// it stops waiting, but the pass runs to its end (counted by
    /// [`AppState::attachment_sweeps_settled`]). For an embedding application's own scheduler.
    /// With sweeping off (`FilesConfig::sweep`, the default) no pass runs and this returns once
    /// the rows are cleaned up.
    ///
    /// # Errors
    /// [`CleanupError`] naming the table whose delete failed.
    pub async fn run_cleanup_once(&self) -> Result<CleanupReport, CleanupError> {
        let report = run_cleanup(self.pool(), &self.inner.config.cleanup).await?;
        self.inner.sweeps.full().await;
        Ok(report)
    }

    /// Resolves once no attachment sweep pass of this app state is running or owed (at once if
    /// none is): the passes after deletes, the clean-up job's and those
    /// [`AppState::run_cleanup_once`] asked for, a further pass owed included. Requests do not
    /// wait for those passes; a test waits here before it looks at the queue or the store, and
    /// the binary waits here at shutdown so that no pass is cut short when the runtime ends.
    /// With sweeping off (`FilesConfig::sweep`, the default) none ever runs: it returns at once.
    pub async fn attachment_sweeps_settled(&self) {
        self.inner.sweeps.settled().await;
    }

    /// Begins the change feed's shutdown: its reader stops, every connection is sent a close
    /// frame ("going away"), and new connections are refused. Call it when the server starts
    /// shutting down; `axum::serve`'s graceful shutdown does not reach upgraded connections.
    pub fn stop_change_feed(&self) {
        self.inner.feed.stop();
    }

    /// Resolves once [`AppState::stop_change_feed`] was called and every change-feed connection
    /// has closed; the binary waits on it, with a time limit, before it exits.
    pub async fn change_feed_closed(&self) {
        self.inner.feed.closed().await;
    }

    pub(crate) fn feed(&self) -> &ChangeFeed {
        &self.inner.feed
    }

    /// The current time, from the clock the sign-in service reads too.
    pub(crate) fn now(&self) -> Timestamp {
        self.inner.clock.now()
    }

    pub(crate) fn pool(&self) -> &PgPool {
        &self.inner.pool
    }

    pub(crate) fn auth(&self) -> &AuthService {
        &self.inner.auth
    }

    /// The client of the sign-in providers, with what it remembers of each.
    pub(crate) fn oidc(&self) -> &OidcClient {
        &self.inner.oidc
    }

    /// The client of the tenants' directories; it keeps no connection between requests.
    pub(crate) fn directory(&self) -> &DirectoryClient {
        &self.inner.directory
    }

    /// The places for directory requests, shared by every request of this server.
    pub(crate) fn directory_gate(&self) -> &DirectoryGate {
        &self.inner.directory_gate
    }

    pub(crate) fn records(&self) -> &Records {
        &self.inner.records
    }

    pub(crate) fn routes(&self) -> &RouteTable {
        &self.inner.routes
    }

    pub(crate) fn config(&self) -> &Config {
        &self.inner.config
    }

    /// The attachment service, or `None` when no content store is configured.
    pub(crate) fn attachments(&self) -> Option<&Attachments> {
        self.inner.attachments.as_deref()
    }

    /// The attachment sweeps of this app state, single-flight.
    pub(crate) fn detached_sweeps(&self) -> &DetachedSweeps {
        &self.inner.sweeps
    }
}
