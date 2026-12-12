// SPDX-License-Identifier: AGPL-3.0-only
//! [`AppState`]: what every handler shares. Nothing in it changes after start: the pool, the
//! sign-in service, the record store, the route table, the configuration, the change feed
//! (whose reader it starts) and the clean-up job (which it starts). Everything a request
//! changes lives in Postgres.

use std::sync::Arc;

use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_auth::{AuthError, AuthService};
use erpcraft_meta::MetaError;
use erpcraft_records::Records;
use sqlx::postgres::PgPool;
use thiserror::Error;
use tokio::runtime::TryCurrentError;

use crate::changes::ChangeFeed;
use crate::cleanup::CleanupJob;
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
}

/// What every handler shares; cheap to clone.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    pool: PgPool,
    auth: AuthService,
    clock: Arc<dyn Clock>,
    records: Records,
    routes: RouteTable,
    config: Config,
    feed: ChangeFeed,
    cleanup: CleanupJob,
}

impl AppState {
    /// The state for `pool`, with the system clock, the platform schema and `config`.
    ///
    /// Starts the change feed's reader on the current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start, the schema's routes are refused, or
    /// there is no Tokio runtime.
    pub fn new(pool: PgPool, config: Config) -> Result<Self, StartError> {
        Self::with_clock(pool, Arc::new(SystemClock), config)
    }

    /// The state for `pool` reading the time from `clock` (a test's fake one), the platform
    /// schema and `config`. The sign-in service gets the same clock, and the server measures a
    /// sign-in lock's `Retry-After` against it, so the two never disagree. Starts the change
    /// feed's reader on the current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start, the schema's routes are refused, or
    /// there is no Tokio runtime.
    pub fn with_clock(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        config: Config,
    ) -> Result<Self, StartError> {
        let auth = AuthService::new(pool.clone(), Arc::clone(&clock)).map_err(StartError::Auth)?;
        let schema = Arc::new(erpcraft_core::platform_schema().map_err(StartError::Schema)?);
        let routes = RouteTable::build(&schema)?;
        let feed = ChangeFeed::start(pool.clone(), &schema, &config.change_feed)?;
        let cleanup = CleanupJob::start(pool.clone(), &config.cleanup)?;
        let records = Records::new(schema);
        let inner = Inner { pool, auth, clock, records, routes, config, feed, cleanup };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// Stops the clean-up job (expired idempotency keys, old rate-limit windows): a run in
    /// progress finishes its current statement and none follows. Call it when the server
    /// starts shutting down; the job also ends when the state is dropped or the pool closed.
    pub fn stop_cleanup(&self) {
        self.inner.cleanup.stop();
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

    pub(crate) fn records(&self) -> &Records {
        &self.inner.records
    }

    pub(crate) fn routes(&self) -> &RouteTable {
        &self.inner.routes
    }

    pub(crate) fn config(&self) -> &Config {
        &self.inner.config
    }
}
