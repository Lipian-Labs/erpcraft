// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's settings (#73): time zone, locale, date and time formats, first day of the week,
//! default country and default currency, each validated in Rust before it reaches the
//! `tenant_settings` record type ([`crate::tenant_settings()`]), whose database table checks them
//! again as the last line. The default country is stored as the id of one of the tenant's own
//! countries; [`CountryCode`] is the code it is looked up by.
//!
//! Every type here reads text with [`std::str::FromStr`] and refuses bad input with an error of
//! its own; [`TenantSettings::from_raw`] reads them all and reports every problem at once.

mod country;
mod date_format;
mod first_day_of_week;
mod locale;
mod select_option;
mod settings;
mod time_format;
mod time_zone;

pub use country::{CountryCode, CountryError};
pub use date_format::DateFormat;
pub use first_day_of_week::FirstDayOfWeek;
pub use locale::{Locale, LocaleError, LocalePart, MAX_LOCALE_LENGTH};
pub use select_option::{SelectOption, UnknownOption};
pub use settings::{
    MAX_SETTING_LENGTH, RawTenantSettings, TenantSettings, TenantSettingsError,
    TenantSettingsErrors,
};
pub use time_format::TimeFormat;
pub use time_zone::{TimeZone, TimeZoneError};
