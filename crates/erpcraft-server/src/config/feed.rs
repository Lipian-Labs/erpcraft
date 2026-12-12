// SPDX-License-Identifier: AGPL-3.0-only
//! [`FeedConfig`]: the change feed's timings and limits, and the environment variables that set
//! some of them.

use std::num::NonZeroU32;
use std::time::Duration;

use super::env::SettingsError;

/// How long the reader waits for a notification before it reads the audit log anyway.
pub const DEFAULT_FALLBACK_POLL: Duration = Duration::from_secs(5);

/// How soon the reader reads again after it saw rows held back by an older transaction still
/// running (that transaction's end sends no notification of its own).
pub const DEFAULT_HELD_BACK_POLL: Duration = Duration::from_millis(250);

/// How long a new connection has to send its `auth` message.
pub const DEFAULT_AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// The most events one subscription is caught up with, event by event, from the audit log;
/// beyond it the subscription gets a `reset`.
pub const DEFAULT_CATCH_UP_LIMIT: u32 = 1000;

/// The largest frame a client may send, in bytes (16 KiB).
pub const DEFAULT_MAX_FRAME_BYTES: usize = 16_384;

/// Messages queued for one connection before a client that does not read is closed.
pub const DEFAULT_OUTGOING_QUEUE: usize = 256;

/// Change-feed connections one principal (a tenant's user) may hold at once.
pub const DEFAULT_CONNECTIONS_PER_PRINCIPAL: u32 = 8;

/// How long a connection's token is trusted before it is checked again, at the next event.
pub const DEFAULT_AUTH_RECHECK: Duration = Duration::from_secs(30);

/// How often the server pings each connection; a connection silent for two of these is closed.
pub const DEFAULT_PING_INTERVAL: Duration = Duration::from_secs(30);

/// Rows the reader keeps for connections that fall behind before they must catch up from the
/// audit log.
pub const DEFAULT_BROADCAST_CAPACITY: usize = 1024;

/// The fallback poll, in milliseconds.
const POLL_MS: &str = "ERPCRAFT_FEED_POLL_MS";
/// The held-back re-poll, in milliseconds.
const HELD_BACK_POLL_MS: &str = "ERPCRAFT_FEED_HELD_BACK_POLL_MS";
/// The `auth` timeout, in whole seconds.
const AUTH_TIMEOUT_SECS: &str = "ERPCRAFT_FEED_AUTH_TIMEOUT_SECS";
/// The catch-up limit, in events.
const CATCH_UP_LIMIT: &str = "ERPCRAFT_FEED_CATCH_UP_LIMIT";
/// The frame limit, in bytes.
const MAX_FRAME_BYTES: &str = "ERPCRAFT_FEED_MAX_FRAME_BYTES";
/// Connections per principal.
const CONNECTIONS_PER_PRINCIPAL: &str = "ERPCRAFT_FEED_CONNECTIONS_PER_USER";

/// The change feed's timings and limits. `FeedConfig::default()` is what production runs;
/// tests shorten the timings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedConfig {
    /// See [`DEFAULT_FALLBACK_POLL`].
    pub fallback_poll: Duration,
    /// See [`DEFAULT_HELD_BACK_POLL`].
    pub held_back_poll: Duration,
    /// See [`DEFAULT_AUTH_TIMEOUT`].
    pub auth_timeout: Duration,
    /// See [`DEFAULT_CATCH_UP_LIMIT`].
    pub catch_up_limit: u32,
    /// See [`DEFAULT_MAX_FRAME_BYTES`].
    pub max_frame_bytes: usize,
    /// See [`DEFAULT_OUTGOING_QUEUE`]; at least 1 is used.
    pub outgoing_queue: usize,
    /// See [`DEFAULT_CONNECTIONS_PER_PRINCIPAL`].
    pub connections_per_principal: u32,
    /// See [`DEFAULT_AUTH_RECHECK`].
    pub auth_recheck: Duration,
    /// See [`DEFAULT_PING_INTERVAL`].
    pub ping_interval: Duration,
    /// See [`DEFAULT_BROADCAST_CAPACITY`]; at least 1 is used.
    pub broadcast_capacity: usize,
}

impl Default for FeedConfig {
    fn default() -> Self {
        Self {
            fallback_poll: DEFAULT_FALLBACK_POLL,
            held_back_poll: DEFAULT_HELD_BACK_POLL,
            auth_timeout: DEFAULT_AUTH_TIMEOUT,
            catch_up_limit: DEFAULT_CATCH_UP_LIMIT,
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            outgoing_queue: DEFAULT_OUTGOING_QUEUE,
            connections_per_principal: DEFAULT_CONNECTIONS_PER_PRINCIPAL,
            auth_recheck: DEFAULT_AUTH_RECHECK,
            ping_interval: DEFAULT_PING_INTERVAL,
            broadcast_capacity: DEFAULT_BROADCAST_CAPACITY,
        }
    }
}

impl FeedConfig {
    /// Sets the fields the environment names (`ERPCRAFT_FEED_*`, read through `lookup`, which
    /// gives a variable's value by name); the rest stay as they are. The binary calls it with
    /// the process's environment after `Settings::from_env`.
    ///
    /// # Errors
    /// [`SettingsError::Invalid`] naming the variable at fault (every value must be a whole
    /// number above zero). The value is never repeated.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        let number = |name: &'static str| -> Result<Option<u32>, SettingsError> {
            lookup(name)
                .map(|text| {
                    let parsed = text.trim().parse::<NonZeroU32>().ok();
                    parsed.map(NonZeroU32::get).ok_or(SettingsError::Invalid(name))
                })
                .transpose()
        };
        if let Some(ms) = number(POLL_MS)? {
            self.fallback_poll = Duration::from_millis(u64::from(ms));
        }
        if let Some(ms) = number(HELD_BACK_POLL_MS)? {
            self.held_back_poll = Duration::from_millis(u64::from(ms));
        }
        if let Some(secs) = number(AUTH_TIMEOUT_SECS)? {
            self.auth_timeout = Duration::from_secs(u64::from(secs));
        }
        if let Some(limit) = number(CATCH_UP_LIMIT)? {
            self.catch_up_limit = limit;
        }
        if let Some(bytes) = number(MAX_FRAME_BYTES)? {
            self.max_frame_bytes =
                usize::try_from(bytes).map_err(|_| SettingsError::Invalid(MAX_FRAME_BYTES))?;
        }
        if let Some(count) = number(CONNECTIONS_PER_PRINCIPAL)? {
            self.connections_per_principal = count;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn read(pairs: &[(&str, &str)]) -> Result<FeedConfig, SettingsError> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        let mut config = FeedConfig::default();
        config.read_env(|name: &str| map.get(name).cloned())?;
        Ok(config)
    }

    #[test]
    fn the_defaults_are_the_issues_numbers() {
        let config = FeedConfig::default();
        assert_eq!(config.fallback_poll, Duration::from_secs(5));
        assert_eq!(config.held_back_poll, Duration::from_millis(250));
        assert_eq!(config.auth_timeout, Duration::from_secs(10));
        assert_eq!(config.catch_up_limit, 1000);
        assert_eq!(config.max_frame_bytes, 16 * 1024);
        assert_eq!(config.connections_per_principal, 8);
        assert_eq!(read(&[]).unwrap(), config);
    }

    #[test]
    fn each_variable_is_read_and_checked() {
        let config = read(&[
            (POLL_MS, "1000"),
            (HELD_BACK_POLL_MS, "50"),
            (AUTH_TIMEOUT_SECS, "3"),
            (CATCH_UP_LIMIT, "10"),
            (MAX_FRAME_BYTES, "2048"),
            (CONNECTIONS_PER_PRINCIPAL, "2"),
        ])
        .unwrap();
        assert_eq!(config.fallback_poll, Duration::from_secs(1));
        assert_eq!(config.held_back_poll, Duration::from_millis(50));
        assert_eq!(config.auth_timeout, Duration::from_secs(3));
        assert_eq!(config.catch_up_limit, 10);
        assert_eq!(config.max_frame_bytes, 2048);
        assert_eq!(config.connections_per_principal, 2);
        for name in [POLL_MS, CATCH_UP_LIMIT, CONNECTIONS_PER_PRINCIPAL] {
            assert_eq!(read(&[(name, "0")]).unwrap_err(), SettingsError::Invalid(name));
            assert_eq!(read(&[(name, "many")]).unwrap_err(), SettingsError::Invalid(name));
        }
    }
}
