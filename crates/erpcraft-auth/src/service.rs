// SPDX-License-Identifier: AGPL-3.0-only
//! [`AuthService`]: sign-in, sessions, users, API keys, agent keys and sign-in providers over
//! Postgres.
//!
//! Its methods live with their subject (`user::store`, `sign_in::flow`, `session::store`,
//! `api_key::store`, `agent_key::store`, `provider`); this file holds what they share.
//!
//! - Every method takes the tenant, and every query names it: there is no row-level security
//!   yet (#91), so `WHERE tenant_id = …` is the isolation. Tokens are looked up by
//!   `(tenant_id, hash)`, so another tenant's token is simply not found.
//! - The service reads its [`Clock`] once per call and writes that time into every row, so a
//!   test moves a fake clock instead of sleeping.
//! - Times cross into SQL as `bigint` microseconds since the epoch (sqlx is built without
//!   `chrono` or `time` here) and are turned into `timestamptz` in the statement:
//!   `'epoch'::timestamptz + $n::bigint * interval '1 microsecond'`. Postgres multiplies the
//!   interval by the value as a `double precision`, which holds every microsecond count exactly
//!   up to 2^53 (the year 2255). They come back as
//!   `(extract(epoch FROM t) * 1000000)::bigint`, exact because `extract` returns `numeric`.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgPool;

use crate::clock::{Clock, Timestamp};
use crate::error::AuthError;
use crate::password::{StoredHash, dummy_hash};

/// Postgres's SQLSTATE for a unique key refusing a row.
const UNIQUE_VIOLATION: &str = "23505";

/// Postgres's SQLSTATE for a foreign key refusing a row.
const FOREIGN_KEY_VIOLATION: &str = "23503";

/// How the constraints that keep a tenant's last local administrator end
/// (`20261225090000_sign_in_providers.sql`, `keep_local_administrator`).
const KEEPS_LOCAL_ADMINISTRATOR: &str = "_keeps_local_administrator";

/// Sign-in and everything that follows from it, for every tenant, over one connection pool.
///
/// The pool's connections should act as `erpcraft_app` (`GRANT erpcraft_app TO <login role>`, then
/// `SET ROLE` or a login role that inherits it); the migrations grant that role exactly what this
/// service needs. Making and revoking agent keys, and the settings of a tenant's sign-in provider,
/// are the exception: only the tables' owner may, which the set-up program (erpcraft-admin) acts
/// as.
pub struct AuthService {
    pool: PgPool,
    clock: Arc<dyn Clock>,
    dummy_hash: StoredHash,
}

impl AuthService {
    /// A service over `pool`, reading the time from `clock` (`SystemClock` outside tests).
    ///
    /// Hashes a dummy password once, for sign-ins with an unknown email, so it takes as long as
    /// one password hash.
    ///
    /// # Errors
    /// As [`crate::password::hash_password`].
    pub fn new(pool: PgPool, clock: Arc<dyn Clock>) -> Result<Self, AuthError> {
        Ok(Self { pool, clock, dummy_hash: dummy_hash()? })
    }

    /// The connection pool.
    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// The current time, read once per call.
    pub(crate) fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// The hash verified when there is no real one.
    pub(crate) fn dummy_hash(&self) -> &StoredHash {
        &self.dummy_hash
    }
}

/// Runs `work` (password hashing) on tokio's blocking threads.
///
/// # Errors
/// `work`'s error, or [`AuthError::Task`] if the thread stopped without an answer.
pub(crate) async fn run_blocking<T, F>(work: F) -> Result<T, AuthError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AuthError> + Send + 'static,
{
    tokio::task::spawn_blocking(work).await.map_err(AuthError::Task)?
}

/// `now` plus `duration`.
///
/// # Errors
/// [`AuthError::TimeOutOfRange`] past the last representable time.
pub(crate) fn later(now: Timestamp, duration: Duration) -> Result<Timestamp, AuthError> {
    now.checked_add(duration).ok_or(AuthError::TimeOutOfRange)
}

/// `true` if `error` is a unique key refusing a row.
pub(crate) fn is_unique_violation(error: &sqlx::Error) -> bool {
    has_sqlstate(error, UNIQUE_VIOLATION)
}

/// `true` if `error` is a foreign key refusing a row.
pub(crate) fn is_foreign_key_violation(error: &sqlx::Error) -> bool {
    has_sqlstate(error, FOREIGN_KEY_VIOLATION)
}

/// `true` if `error` is the constraint or trigger named `constraint` refusing a change.
pub(crate) fn is_refused_by(error: &sqlx::Error, constraint: &str) -> bool {
    constraint_of(error) == Some(constraint)
}

/// The error of a write that could take away a tenant's last local administrator:
/// [`AuthError::LastLocalAdministrator`] when Postgres refused it for that.
pub(crate) fn guarded_write(error: sqlx::Error) -> AuthError {
    let is_last =
        constraint_of(&error).is_some_and(|name| name.ends_with(KEEPS_LOCAL_ADMINISTRATOR));
    if is_last { AuthError::LastLocalAdministrator } else { AuthError::Database(error) }
}

/// The constraint `error` names, if it is one refusing a change.
fn constraint_of(error: &sqlx::Error) -> Option<&str> {
    error.as_database_error().and_then(|database| database.constraint())
}

fn has_sqlstate(error: &sqlx::Error, sqlstate: &str) -> bool {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .is_some_and(|code| code == sqlstate)
}
