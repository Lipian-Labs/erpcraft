// SPDX-License-Identifier: AGPL-3.0-only
//! The connection: the database URL from [`DATABASE_URL_VAR`] only (never an argument, which
//! other users of the machine can see), never printed, and a pool of one connection, since the
//! program does one thing at a time.
//!
//! The URL carries the runner's password, so a connection that leaves this machine must have its
//! `sslmode` named in the URL (erpcraft-db's `check_tls`, which erpcraft-server applies to its
//! own URL too).

use std::ffi::OsString;
use std::str::FromStr;

use erpcraft_db::{HOST_ADDRESS_VAR, check_tls};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

use crate::error::AdminError;

/// The variable holding the Postgres URL of the migration runner, next to the server's
/// `ERPCRAFT_DATABASE_URL` (a different role).
pub const DATABASE_URL_VAR: &str = "ERPCRAFT_ADMIN_DATABASE_URL";

/// How the program's sessions are named in `pg_stat_activity`.
const APPLICATION_NAME: &str = "erpcraft-admin";

/// Connections in the pool: one step runs at a time.
const POOL_SIZE: u32 = 1;

/// The connection options in `value`, the variable's value if it is set. Its parse error is
/// dropped, never shown: it could repeat the URL, password and all.
///
/// # Errors
/// [`AdminError::DatabaseUrlMissing`], [`AdminError::DatabaseUrlInvalid`] or
/// [`AdminError::DatabaseUrlWithoutTls`].
pub fn options_from(value: Option<OsString>) -> Result<PgConnectOptions, AdminError> {
    let value = value.ok_or(AdminError::DatabaseUrlMissing)?;
    let url = value.into_string().map_err(|_| AdminError::DatabaseUrlInvalid)?;
    let options = PgConnectOptions::from_str(&url).map_err(|_| AdminError::DatabaseUrlInvalid)?;
    // Read as sqlx reads it in `from_str` above: `std::env::var`, so a value that is not UTF-8
    // counts as unset there too.
    let inherited_address = std::env::var(HOST_ADDRESS_VAR).ok();
    check_tls(&url, &options, inherited_address.as_deref())?;
    Ok(options.application_name(APPLICATION_NAME))
}

/// Opens the pool, connecting at once so a wrong URL or password fails before anything else.
///
/// # Errors
/// [`AdminError::Connect`].
pub async fn connect(options: PgConnectOptions) -> Result<PgPool, AdminError> {
    PgPoolOptions::new()
        .max_connections(POOL_SIZE)
        .connect_with(options)
        .await
        .map_err(AdminError::Connect)
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn an_unset_variable_is_named() {
        let error = options_from(None).unwrap_err();
        assert!(matches!(error, AdminError::DatabaseUrlMissing));
    }

    #[test]
    fn a_bad_url_is_refused_without_repeating_it() {
        let value = OsString::from("postgres://ana:hunter2@db:not-a-port/erp");
        let error = options_from(Some(value)).unwrap_err();
        assert!(matches!(error, AdminError::DatabaseUrlInvalid));
        assert!(error.source().is_none());
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }

    #[test]
    fn a_remote_host_without_sslmode_is_refused_without_repeating_the_url() {
        // The URL's own address decides before PGHOSTADDR, so the test does not depend on it.
        let value =
            OsString::from("postgres://runner:hunter2@db.example.com/erpcraft?hostaddr=192.0.2.1");
        let error = options_from(Some(value)).unwrap_err();
        assert!(matches!(error, AdminError::DatabaseUrlWithoutTls(_)), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("hunter2"));
        assert!(error.to_string().contains("sslmode=verify-full"));
    }

    #[test]
    fn a_good_url_is_read() {
        // A mode named, so the rule passes whatever PGHOSTADDR holds where the test runs.
        let value =
            OsString::from("postgres://runner:secret@localhost:5432/erpcraft?sslmode=disable");
        let options = options_from(Some(value)).expect("a valid URL");
        assert_eq!(options.get_database(), Some("erpcraft"));
        assert_eq!(options.get_username(), "runner");
    }
}
