// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's time zone: an IANA time zone name (`America/Chicago`, `Etc/UTC`).
//!
//! The names come from `jiff`'s bundled copy of the IANA database, compiled into ERPCraft, so every
//! platform accepts the same list. The database holds its own list as well (`pg_timezone_names`,
//! checked by a trigger in `20261212090000_tenant_settings.sql`); the two come from different
//! releases of the IANA data and may differ by a recently added or removed zone.

use std::fmt;
use std::str::FromStr;

use jiff::tz::TimeZone as Zone;

/// The default zone's name.
const DEFAULT_NAME: &str = "Etc/UTC";

/// A time zone the IANA database knows, by its name.
#[derive(Clone, Debug)]
pub struct TimeZone {
    name: String,
    zone: Zone,
}

impl PartialEq for TimeZone {
    /// Two time zones are the same when their names are: `UTC` and `Etc/UTC` stay apart, as the
    /// stored setting does.
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for TimeZone {}

/// Why a time zone name was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TimeZoneError {
    /// The name is not one of the IANA database's (names are case-sensitive).
    #[error("{value:?} is not an IANA time zone name: use one such as Etc/UTC or America/Chicago")]
    Unknown {
        /// The name as given.
        value: String,
    },
}

impl TimeZone {
    /// The IANA name, as the IANA database writes it.
    pub fn as_str(&self) -> &str {
        &self.name
    }

    /// The zone, for converting instants to local time.
    pub fn tz(&self) -> &Zone {
        &self.zone
    }
}

impl Default for TimeZone {
    /// `Etc/UTC`, ERPCraft's default until a tenant chooses its own.
    fn default() -> Self {
        Self { name: DEFAULT_NAME.to_owned(), zone: Zone::UTC }
    }
}

impl FromStr for TimeZone {
    type Err = TimeZoneError;

    /// Reads an IANA name exactly as written: no trimming, no change of case. The database is
    /// searched without regard to case, so a name is accepted only if it comes back as written.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let unknown = || TimeZoneError::Unknown { value: value.to_owned() };
        let zone = Zone::get(value).map_err(|_| unknown())?;
        if zone.iana_name() != Some(value) {
            return Err(unknown());
        }
        Ok(Self { name: value.to_owned(), zone })
    }
}

impl fmt::Display for TimeZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_default_to_etc_utc() {
        assert_eq!(TimeZone::default().as_str(), "Etc/UTC");
    }

    #[test]
    fn should_accept_iana_names_and_keep_them() {
        for name in ["America/Chicago", "Europe/Berlin", "Asia/Kolkata", "Etc/UTC", "UTC"] {
            let zone: TimeZone = name.parse().unwrap();
            assert_eq!(zone.as_str(), name);
            assert_eq!(zone.to_string(), name);
        }
    }

    #[test]
    fn should_refuse_unknown_names() {
        for name in ["", "Mars/Olympus_Mons", "america/chicago", " Etc/UTC", "Etc/UTC ", "+05:00"] {
            assert_eq!(
                name.parse::<TimeZone>(),
                Err(TimeZoneError::Unknown { value: name.to_owned() }),
                "{name:?}"
            );
        }
    }
}
