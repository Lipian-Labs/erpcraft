// SPDX-License-Identifier: AGPL-3.0-only
//! The server's database URL read into connection options, under the rule erpcraft-admin applies
//! to its own: a connection that leaves this machine must name its `sslmode` in the URL
//! (erpcraft-db's `check_tls`). sqlx's default, `prefer`, falls back to plaintext when TLS is
//! declined, which would send the server's password and every row in clear.

use std::str::FromStr;

use erpcraft_db::{RemoteEndpoint, TlsCheckError, check_tls};
use sqlx::postgres::PgConnectOptions;
use thiserror::Error;

/// Why the database URL was refused. Neither case keeps the URL or its parse error: either could
/// repeat the password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum DatabaseUrlError {
    /// The URL is not one sqlx takes.
    #[error("ERPCRAFT_DATABASE_URL is not a valid Postgres URL")]
    Invalid,
    /// The connection would leave this machine without the URL naming its TLS mode.
    #[error(
        "ERPCRAFT_DATABASE_URL reaches {0} without naming sslmode: add sslmode=verify-full to the \
         URL (or name a weaker mode on purpose), so the server's password and data never travel \
         in clear"
    )]
    WithoutTls(RemoteEndpoint),
}

impl From<TlsCheckError> for DatabaseUrlError {
    fn from(error: TlsCheckError) -> Self {
        match error {
            TlsCheckError::InvalidUrl => Self::Invalid,
            TlsCheckError::WithoutTls(endpoint) => Self::WithoutTls(endpoint),
        }
    }
}

/// The connection options in `url`, once the TLS rule holds. `inherited_address` is the value of
/// `PGHOSTADDR` (`erpcraft_db::HOST_ADDRESS_VAR`) the process inherited, if any: sqlx reads it
/// while parsing, and it can take the connection to another machine whatever the URL's host.
///
/// # Errors
/// [`DatabaseUrlError::Invalid`] or [`DatabaseUrlError::WithoutTls`].
pub fn database_options(
    url: &str,
    inherited_address: Option<&str>,
) -> Result<PgConnectOptions, DatabaseUrlError> {
    let options = PgConnectOptions::from_str(url).map_err(|_| DatabaseUrlError::Invalid)?;
    check_tls(url, &options, inherited_address)?;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    // The password is given as the `password` parameter, which sqlx reads as it reads one before
    // the host. Every URL names its own `hostaddr` or `sslmode`, or passes the inherited address,
    // so no test depends on the PGHOSTADDR of the machine it runs on.

    /// The text of `error` in `Display` and `Debug`.
    fn both_forms(error: &DatabaseUrlError) -> String {
        format!("{error} {error:?}")
    }

    #[test]
    fn a_remote_host_without_sslmode_is_refused_without_repeating_the_url() {
        let url = "postgres://db.example.com/erpcraft?user=server&password=hunter2";
        let error = database_options(url, None).unwrap_err();
        assert_eq!(error, DatabaseUrlError::WithoutTls(RemoteEndpoint::Host));
        assert!(!both_forms(&error).contains("hunter2"));
        assert!(!both_forms(&error).contains("db.example.com"));
        assert!(error.to_string().contains("sslmode=verify-full"));
    }

    #[test]
    fn an_inherited_remote_address_without_sslmode_is_refused() {
        let url = "postgres://localhost/erpcraft?user=server&password=hunter2";
        let error = database_options(url, Some("192.0.2.1")).unwrap_err();
        assert_eq!(error, DatabaseUrlError::WithoutTls(RemoteEndpoint::EnvironmentHostAddress));
        assert!(!both_forms(&error).contains("192.0.2.1"));
        assert!(error.to_string().contains("PGHOSTADDR"));
    }

    #[test]
    fn this_machine_needs_no_mode() {
        let url = "postgres://localhost:5432/erpcraft?user=server&password=secret";
        let options = database_options(url, None).expect("a local URL");
        assert_eq!(options.get_database(), Some("erpcraft"));
        assert_eq!(options.get_username(), "server");
    }

    #[test]
    fn a_remote_host_that_names_its_mode_is_read() {
        let url = "postgres://db.example.com/erpcraft?user=server&sslmode=verify-full";
        let options = database_options(url, Some("192.0.2.1")).expect("a mode named");
        assert_eq!(options.get_host(), "db.example.com");
    }

    #[test]
    fn a_bad_url_is_refused_without_repeating_it() {
        let url = "postgres://db:not-a-port/erp?password=hunter2";
        let error = database_options(url, None).unwrap_err();
        assert_eq!(error, DatabaseUrlError::Invalid);
        assert!(error.source().is_none());
        assert!(!both_forms(&error).contains("hunter2"));
    }
}
