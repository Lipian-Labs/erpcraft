// SPDX-License-Identifier: AGPL-3.0-only
//! The connection pool, set up to recover by itself after a database failover:
//!
//! - opened lazily, so the server starts (and answers `/healthz`, and `/readyz` with 503) while
//!   the database is away, and connects once it is back;
//! - each connection is tested before a request gets it, so one cut by a failover is dropped
//!   and replaced instead of failing the request;
//! - a request waits a bounded time for a connection, then gets `UNAVAILABLE`;
//! - connections are renewed after a fixed lifetime, so the pool follows a moved primary;
//! - Postgres ends any statement that runs too long, and any transaction left idle.

use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

use crate::config::PoolSettings;

/// The name the server's connections show in `pg_stat_activity`.
const APPLICATION_NAME: &str = "erpcraft-server";

/// Switches the connection to the configured role; a GUC, so it takes a bound value.
const SET_ROLE: &str = "SELECT set_config('role', $1, false)";

/// A pool over `options` that connects on first use, following `settings`. The role in
/// `settings` must be a plain identifier (`Settings` checks it); it is bound, never spliced.
pub fn connect_lazy(options: PgConnectOptions, settings: &PoolSettings) -> PgPool {
    let options = options.application_name(APPLICATION_NAME).options([
        ("statement_timeout", millis(settings.statement_timeout)),
        ("idle_in_transaction_session_timeout", millis(settings.idle_in_transaction_timeout)),
    ]);
    let pool = PgPoolOptions::new()
        .max_connections(settings.max_connections.get())
        .min_connections(0)
        .acquire_timeout(settings.acquire_timeout)
        .max_lifetime(settings.max_lifetime)
        .idle_timeout(settings.idle_timeout)
        .test_before_acquire(true);
    let pool = match settings.role.clone() {
        Some(role) => pool.after_connect(move |conn, _meta| {
            let role = role.clone();
            Box::pin(async move {
                sqlx::query(SET_ROLE).bind(role).execute(&mut *conn).await?;
                Ok(())
            })
        }),
        None => pool,
    };
    pool.connect_lazy_with(options)
}

/// `duration` in whole milliseconds, as Postgres reads a timeout setting.
fn millis(duration: Duration) -> String {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeouts_are_written_in_milliseconds() {
        assert_eq!(millis(Duration::from_secs(20)), "20000");
        assert_eq!(millis(Duration::from_millis(1)), "1");
    }
}
