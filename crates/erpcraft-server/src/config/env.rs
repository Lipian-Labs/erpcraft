// SPDX-License-Identifier: AGPL-3.0-only
//! [`Settings`]: what the binary reads from the environment. The database URL holds a password,
//! so `Debug` never shows it and no error repeats a value read.

use std::fmt;
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::time::Duration;

use thiserror::Error;

use super::cors::InvalidOrigin;
use super::proxies::InvalidRange;
use super::settings::{Config, PoolSettings};

/// Where the server listens when `ERPCRAFT_LISTEN` is not set: this machine only.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8080";

/// The log filter when `ERPCRAFT_LOG` is not set.
const DEFAULT_LOG_FILTER: &str = "info";

/// The Postgres URL, with the login role's password (required).
const DATABASE_URL: &str = "ERPCRAFT_DATABASE_URL";
/// `host:port` to listen on.
const LISTEN: &str = "ERPCRAFT_LISTEN";
/// The role each connection switches to (`erpcraft_app`).
const DATABASE_ROLE: &str = "ERPCRAFT_DATABASE_ROLE";
/// Most connections in the pool.
const MAX_CONNECTIONS: &str = "ERPCRAFT_DATABASE_MAX_CONNECTIONS";
/// The request timeout, in whole seconds.
const REQUEST_TIMEOUT_SECS: &str = "ERPCRAFT_REQUEST_TIMEOUT_SECS";
/// The log filter (`tracing_subscriber::EnvFilter` syntax).
const LOG: &str = "ERPCRAFT_LOG";

/// The longest Postgres identifier, in bytes.
const MAX_ROLE_LENGTH: usize = 63;

/// Everything the binary needs to start.
#[derive(Clone)]
pub struct Settings {
    /// The Postgres URL. Secret: never logged.
    pub database_url: String,
    /// Where to listen.
    pub listen: SocketAddr,
    /// The pool's sizes, timeouts and role.
    pub pool: PoolSettings,
    /// The app's timeouts and limits.
    pub config: Config,
    /// The log filter.
    pub log_filter: String,
}

impl fmt::Debug for Settings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Settings")
            .field("database_url", &"<redacted>")
            .field("listen", &self.listen)
            .field("pool", &self.pool)
            .field("config", &self.config)
            .field("log_filter", &self.log_filter)
            .finish()
    }
}

/// A setting that is missing or can't be read. Names the variable, never its value.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SettingsError {
    /// A required variable is not set.
    #[error("{0} is not set")]
    Missing(&'static str),
    /// A variable is set to something that can't be used.
    #[error("{0} is not valid")]
    Invalid(&'static str),
    /// A list of proxy addresses holds an entry that is neither an address nor a range. The
    /// message names the variable; the cause names the entry, which is never a secret.
    #[error("{variable} is not valid")]
    InvalidProxies {
        /// The variable at fault.
        variable: &'static str,
        /// The entry that could not be read.
        #[source]
        source: InvalidRange,
    },
    /// A list of browser origins holds an entry that is not an origin as a browser writes one.
    /// The message names the variable; the cause names the entry, which is never a secret.
    #[error("{variable} is not valid")]
    InvalidOrigins {
        /// The variable at fault.
        variable: &'static str,
        /// The entry that could not be read.
        #[source]
        source: InvalidOrigin,
    },
}

impl Settings {
    /// The settings from the process's environment.
    ///
    /// # Errors
    /// [`SettingsError`] naming the variable at fault.
    pub fn from_env() -> Result<Self, SettingsError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// The settings from `lookup`, which gives a variable's value by name (tests pass a map).
    ///
    /// # Errors
    /// [`SettingsError`] naming the variable at fault.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, SettingsError> {
        let database_url = lookup(DATABASE_URL)
            .filter(|url| !url.trim().is_empty())
            .ok_or(SettingsError::Missing(DATABASE_URL))?;
        let listen_text = lookup(LISTEN).unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
        let listen = listen_text.parse().map_err(|_| SettingsError::Invalid(LISTEN))?;
        let mut pool = PoolSettings::default();
        if let Some(role) = lookup(DATABASE_ROLE) {
            pool.role = Some(checked_role(role)?);
        }
        if let Some(max) = lookup(MAX_CONNECTIONS) {
            pool.max_connections = positive(&max).ok_or(SettingsError::Invalid(MAX_CONNECTIONS))?;
        }
        let mut config = Config::default();
        if let Some(secs) = lookup(REQUEST_TIMEOUT_SECS) {
            let secs = positive(&secs).ok_or(SettingsError::Invalid(REQUEST_TIMEOUT_SECS))?;
            config.request_timeout = Duration::from_secs(u64::from(secs.get()));
        }
        let log_filter = lookup(LOG).unwrap_or_else(|| DEFAULT_LOG_FILTER.to_owned());
        Ok(Self { database_url, listen, pool, config, log_filter })
    }
}

/// `text` as a number above zero.
fn positive(text: &str) -> Option<NonZeroU32> {
    text.trim().parse::<NonZeroU32>().ok()
}

/// `role` if it is a plain lower-case Postgres identifier, the only kind ERPCraft's roles use.
fn checked_role(role: String) -> Result<String, SettingsError> {
    let mut bytes = role.bytes();
    let first_ok = bytes.next().is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_');
    let rest_ok =
        bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if first_ok && rest_ok && role.len() <= MAX_ROLE_LENGTH {
        Ok(role)
    } else {
        Err(SettingsError::Invalid(DATABASE_ROLE))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn read(pairs: &[(&str, &str)]) -> Result<Settings, SettingsError> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        Settings::from_lookup(|name| map.get(name).cloned())
    }

    #[test]
    fn only_the_database_url_is_required() {
        let settings = read(&[(DATABASE_URL, "postgres://u:secret@db/erp")]).unwrap();
        assert_eq!(settings.listen, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(settings.pool, PoolSettings::default());
        assert_eq!(settings.config, Config::default());
        assert_eq!(read(&[]).unwrap_err(), SettingsError::Missing(DATABASE_URL));
    }

    #[test]
    fn debug_never_shows_the_database_url() {
        let settings = read(&[(DATABASE_URL, "postgres://u:pass-phrase@db-host/erp")]).unwrap();
        let shown = format!("{settings:?}");
        assert!(!shown.contains("pass-phrase") && !shown.contains("db-host"), "{shown}");
    }

    #[test]
    fn each_optional_variable_is_read_and_checked() {
        let settings = read(&[
            (DATABASE_URL, "postgres://db/erp"),
            (LISTEN, "0.0.0.0:9000"),
            (DATABASE_ROLE, "erpcraft_app"),
            (MAX_CONNECTIONS, "4"),
            (REQUEST_TIMEOUT_SECS, "5"),
        ])
        .unwrap();
        assert_eq!(settings.listen, "0.0.0.0:9000".parse().unwrap());
        assert_eq!(settings.pool.role.as_deref(), Some("erpcraft_app"));
        assert_eq!(settings.pool.max_connections.get(), 4);
        assert_eq!(settings.config.request_timeout, Duration::from_secs(5));
        for (name, bad) in [
            (LISTEN, "localhost"),
            (DATABASE_ROLE, "App; DROP"),
            (MAX_CONNECTIONS, "0"),
            (REQUEST_TIMEOUT_SECS, "-1"),
        ] {
            let error = read(&[(DATABASE_URL, "postgres://db/erp"), (name, bad)]).unwrap_err();
            assert_eq!(error, SettingsError::Invalid(name));
        }
    }
}
