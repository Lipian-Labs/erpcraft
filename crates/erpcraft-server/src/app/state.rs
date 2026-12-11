// SPDX-License-Identifier: AGPL-3.0-only
//! [`AppState`]: what every handler shares. Nothing in it changes after start: the pool, the
//! sign-in service, the record store, the route table and the configuration. Everything a
//! request changes lives in Postgres.

use std::sync::Arc;

use erpcraft_auth::clock::{Clock, SystemClock, Timestamp};
use erpcraft_auth::{AuthError, AuthService};
use erpcraft_meta::MetaError;
use erpcraft_records::Records;
use sqlx::postgres::PgPool;
use thiserror::Error;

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
}

impl AppState {
    /// The state for `pool`, with the system clock, the platform schema and `config`.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start or the schema's routes are refused.
    pub fn new(pool: PgPool, config: Config) -> Result<Self, StartError> {
        Self::with_clock(pool, Arc::new(SystemClock), config)
    }

    /// The state for `pool` reading the time from `clock` (a test's fake one), the platform
    /// schema and `config`. The sign-in service gets the same clock, and the server measures a
    /// sign-in lock's `Retry-After` against it, so the two never disagree.
    ///
    /// # Errors
    /// [`StartError`] if the sign-in service can't start or the schema's routes are refused.
    pub fn with_clock(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        config: Config,
    ) -> Result<Self, StartError> {
        let auth = AuthService::new(pool.clone(), Arc::clone(&clock)).map_err(StartError::Auth)?;
        let schema = Arc::new(erpcraft_core::platform_schema().map_err(StartError::Schema)?);
        let routes = RouteTable::build(&schema)?;
        let records = Records::new(schema);
        Ok(Self { inner: Arc::new(Inner { pool, auth, clock, records, routes, config }) })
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
