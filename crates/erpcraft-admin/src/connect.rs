// SPDX-License-Identifier: AGPL-3.0-only
//! The connection: the database URL from [`DATABASE_URL_VAR`] only (never an argument, which
//! other users of the machine can see), never printed, and a pool of one connection, since the
//! program does one thing at a time.
//!
//! The URL carries the runner's password, and sqlx's default `sslmode` is `prefer`: it falls back
//! to plaintext when the server (or someone in between) declines TLS. So a URL that names a host
//! other than this machine (loopback or a Unix socket) must say its `sslmode`: `verify-full` to
//! be safe, or a weaker mode chosen on purpose. erpcraft-server takes its URL as it is.

use std::ffi::OsString;
use std::net::IpAddr;
use std::str::FromStr;

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};

use crate::error::AdminError;

/// The variable holding the Postgres URL of the migration runner, next to the server's
/// `ERPCRAFT_DATABASE_URL` (a different role).
pub const DATABASE_URL_VAR: &str = "ERPCRAFT_ADMIN_DATABASE_URL";

/// How the program's sessions are named in `pg_stat_activity`.
const APPLICATION_NAME: &str = "erpcraft-admin";

/// Connections in the pool: one step runs at a time.
const POOL_SIZE: u32 = 1;

/// The URL parameters sqlx reads as the TLS mode.
const SSL_MODE_KEYS: [&str; 2] = ["sslmode", "ssl-mode"];

/// The URL parameter that gives the server's address apart from its host name.
const HOST_ADDRESS_KEY: &str = "hostaddr";

/// The connection options in `value`, the variable's value if it is set. Its parse error is
/// dropped, never shown: it could repeat the URL, password and all.
///
/// # Errors
/// [`AdminError::DatabaseUrlMissing`] or [`AdminError::DatabaseUrlInvalid`].
pub fn options_from(value: Option<OsString>) -> Result<PgConnectOptions, AdminError> {
    let value = value.ok_or(AdminError::DatabaseUrlMissing)?;
    let url = value.into_string().map_err(|_| AdminError::DatabaseUrlInvalid)?;
    let options = PgConnectOptions::from_str(&url).map_err(|_| AdminError::DatabaseUrlInvalid)?;
    if !names_ssl_mode(&url) && !is_this_machine(&options, &url) {
        return Err(AdminError::DatabaseUrlWithoutTls);
    }
    Ok(options.application_name(APPLICATION_NAME))
}

/// The URL's query parameters as `(key, value)`, undecoded; enough to tell which keys are there.
fn query_pairs(url: &str) -> impl Iterator<Item = (&str, &str)> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    let query = query.split_once('#').map_or(query, |(query, _)| query);
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
}

/// `true` when the URL says its TLS mode itself.
fn names_ssl_mode(url: &str) -> bool {
    query_pairs(url).any(|(key, _)| SSL_MODE_KEYS.contains(&key))
}

/// `true` when the connection stays on this machine: a Unix socket, or a loopback host (and a
/// loopback `hostaddr`, if one is given).
fn is_this_machine(options: &PgConnectOptions, url: &str) -> bool {
    if options.get_socket().is_some() {
        return true;
    }
    let address_is_local = query_pairs(url)
        .filter(|(key, _)| *key == HOST_ADDRESS_KEY)
        .all(|(_, value)| value.parse::<IpAddr>().is_ok_and(|address| address.is_loopback()));
    address_is_local && is_loopback_host(options.get_host())
}

/// `true` for `localhost` or a loopback address (IPv6 in brackets or not).
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || bare.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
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
        for url in [
            "postgres://runner:hunter2@db.example.com/erpcraft",
            "postgres://runner:hunter2@10.0.0.5:5432/erpcraft?application_name=x",
            "postgres://runner:hunter2@localhost/erpcraft?hostaddr=10.0.0.5",
        ] {
            let error = options_from(Some(OsString::from(url))).unwrap_err();
            assert!(matches!(error, AdminError::DatabaseUrlWithoutTls), "{url}: {error:?}");
            assert!(!format!("{error} {error:?}").contains("hunter2"));
            assert!(error.to_string().contains("sslmode=verify-full"));
        }
    }

    #[test]
    fn a_remote_host_with_any_sslmode_named_is_the_operators_choice() {
        for url in [
            "postgres://runner:secret@db.example.com/erpcraft?sslmode=verify-full",
            "postgres://runner:secret@db.example.com/erpcraft?ssl-mode=require",
            "postgres://runner:secret@db.example.com/erpcraft?application_name=x&sslmode=disable",
        ] {
            assert!(options_from(Some(OsString::from(url))).is_ok(), "{url}");
        }
    }

    #[test]
    fn this_machine_needs_no_sslmode() {
        for url in [
            "postgres://runner:secret@localhost/erpcraft",
            "postgres://runner:secret@LOCALHOST:5433/erpcraft",
            "postgres://runner:secret@127.0.0.1/erpcraft",
            "postgres://runner:secret@[::1]:5432/erpcraft",
            "postgres://runner:secret@localhost/erpcraft?hostaddr=127.0.0.1",
            "postgres://runner:secret@%2Fvar%2Frun%2Fpostgresql/erpcraft",
            "postgres://runner:secret@localhost/erpcraft?host=/var/run/postgresql",
        ] {
            assert!(options_from(Some(OsString::from(url))).is_ok(), "{url}");
        }
    }

    #[test]
    fn a_good_url_is_read() {
        let value = OsString::from("postgres://runner:secret@localhost:5432/erpcraft");
        let options = options_from(Some(value)).expect("a valid URL");
        assert_eq!(options.get_database(), Some("erpcraft"));
        assert_eq!(options.get_username(), "runner");
    }
}
