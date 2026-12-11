// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's settings, every part validated: what `tenant_settings` holds, read from raw text
//! (a form or a request body) with every problem reported at once.

use erpcraft_meta::DEFAULT_DATA_LENGTH;

use super::country::{CountryCode, CountryError};
use super::date_format::DateFormat;
use super::first_day_of_week::FirstDayOfWeek;
use super::locale::{Locale, LocaleError};
use super::select_option::{SelectOption, UnknownOption};
use super::time_format::TimeFormat;
use super::time_zone::{TimeZone, TimeZoneError};

/// Longest value any setting may have, in characters: the width of a text column.
pub const MAX_SETTING_LENGTH: usize = DEFAULT_DATA_LENGTH as usize;

/// A tenant's settings, as text, before they are checked. An optional value that is `None`, empty
/// or only white space is not set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawTenantSettings<'input> {
    /// An IANA time zone name.
    pub time_zone: &'input str,
    /// A BCP 47 locale tag.
    pub locale: &'input str,
    /// One of [`DateFormat`]'s text forms.
    pub date_format: &'input str,
    /// One of [`TimeFormat`]'s text forms.
    pub time_format: &'input str,
    /// One of [`FirstDayOfWeek`]'s text forms.
    pub first_day_of_the_week: &'input str,
    /// An ISO 3166-1 alpha-2 country code that ISO assigns; the server stores the id of the
    /// tenant's country with that code.
    pub country: Option<&'input str>,
    /// The name of one of the tenant's currencies.
    pub default_currency: Option<&'input str>,
}

/// A tenant's settings, every part checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantSettings {
    time_zone: TimeZone,
    locale: Locale,
    date_format: DateFormat,
    time_format: TimeFormat,
    first_day_of_the_week: FirstDayOfWeek,
    country: Option<CountryCode>,
    default_currency: Option<String>,
}

/// One problem with a tenant's settings.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TenantSettingsError {
    /// A value is longer than any setting may be; it was not looked at further.
    #[error("{field} is {length} characters long, more than the {limit} a setting may have")]
    TooLong {
        /// The setting (`time_zone`).
        field: &'static str,
        /// Its length in characters.
        length: usize,
        /// [`MAX_SETTING_LENGTH`].
        limit: usize,
    },
    /// The time zone is not an IANA name.
    #[error("time_zone: {0}")]
    TimeZone(TimeZoneError),
    /// The locale is not a BCP 47 tag ERPCraft accepts.
    #[error("locale: {0}")]
    Locale(LocaleError),
    /// The date format is not one of [`DateFormat`]'s.
    #[error("date_format: {0}")]
    DateFormat(UnknownOption),
    /// The time format is not one of [`TimeFormat`]'s.
    #[error("time_format: {0}")]
    TimeFormat(UnknownOption),
    /// The first day of the week is not a day's name.
    #[error("first_day_of_the_week: {0}")]
    FirstDayOfWeek(UnknownOption),
    /// The country is not an ISO 3166-1 alpha-2 code, or not one ISO assigns.
    #[error("country: {0}")]
    Country(CountryError),
    /// The default currency's name has white space around it or holds control characters.
    #[error(
        "default_currency: {value:?} is not a currency name: no white space around it and no \
         control characters"
    )]
    DefaultCurrency {
        /// The name as given.
        value: String,
    },
}

/// Every problem found in a tenant's settings, in the order of the fields; never empty.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the tenant settings were refused: {}", join(.0))]
pub struct TenantSettingsErrors(Vec<TenantSettingsError>);

impl TenantSettingsErrors {
    /// The problems, in the order of the fields.
    pub fn problems(&self) -> &[TenantSettingsError] {
        &self.0
    }
}

fn join(problems: &[TenantSettingsError]) -> String {
    problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

impl TenantSettings {
    /// Checks every setting in `raw`.
    ///
    /// # Errors
    /// [`TenantSettingsErrors`] with every problem found, not only the first.
    pub fn from_raw(raw: &RawTenantSettings<'_>) -> Result<Self, TenantSettingsErrors> {
        let mut problems = Vec::new();
        let checked = Checked::from_raw(raw, &mut problems);
        checked.complete().ok_or(TenantSettingsErrors(problems))
    }

    /// The time zone.
    pub fn time_zone(&self) -> &TimeZone {
        &self.time_zone
    }

    /// The locale, which also decides how numbers are written ([`Locale::number_format`]).
    pub fn locale(&self) -> &Locale {
        &self.locale
    }

    /// How dates are written.
    pub fn date_format(&self) -> DateFormat {
        self.date_format
    }

    /// How times of day are written.
    pub fn time_format(&self) -> TimeFormat {
        self.time_format
    }

    /// The day weeks start on.
    pub fn first_day_of_the_week(&self) -> FirstDayOfWeek {
        self.first_day_of_the_week
    }

    /// The default country, if one is set.
    pub fn country(&self) -> Option<&CountryCode> {
        self.country.as_ref()
    }

    /// The name of the default currency, if one is set. The server resolves it to one of the
    /// tenant's own currencies; the database refuses a currency of another tenant.
    pub fn default_currency(&self) -> Option<&str> {
        self.default_currency.as_deref()
    }
}

impl Default for TenantSettings {
    /// ERPCraft's defaults, which are also the database's column defaults: `Etc/UTC`, `en-US`,
    /// `yyyy-mm-dd`, `HH:mm:ss`, weeks from Sunday (Frappe's default), no country, no currency.
    fn default() -> Self {
        Self {
            time_zone: TimeZone::default(),
            locale: Locale::default(),
            date_format: DateFormat::default(),
            time_format: TimeFormat::default(),
            first_day_of_the_week: FirstDayOfWeek::default(),
            country: None,
            default_currency: None,
        }
    }
}

/// Each setting checked on its own: `None` where it was refused (the problem is recorded), and for
/// an optional setting `Some(None)` where it is not set.
struct Checked {
    time_zone: Option<TimeZone>,
    locale: Option<Locale>,
    date_format: Option<DateFormat>,
    time_format: Option<TimeFormat>,
    first_day_of_the_week: Option<FirstDayOfWeek>,
    country: Option<Option<CountryCode>>,
    default_currency: Option<Option<String>>,
}

impl Checked {
    fn from_raw(raw: &RawTenantSettings<'_>, problems: &mut Vec<TenantSettingsError>) -> Self {
        Self {
            time_zone: check(problems, ("time_zone", raw.time_zone), |value| {
                value.parse().map_err(TenantSettingsError::TimeZone)
            }),
            locale: check(problems, ("locale", raw.locale), |value| {
                value.parse().map_err(TenantSettingsError::Locale)
            }),
            date_format: check(problems, ("date_format", raw.date_format), |value| {
                DateFormat::from_option(value).map_err(TenantSettingsError::DateFormat)
            }),
            time_format: check(problems, ("time_format", raw.time_format), |value| {
                TimeFormat::from_option(value).map_err(TenantSettingsError::TimeFormat)
            }),
            first_day_of_the_week: check(
                problems,
                ("first_day_of_the_week", raw.first_day_of_the_week),
                |value| {
                    FirstDayOfWeek::from_option(value).map_err(TenantSettingsError::FirstDayOfWeek)
                },
            ),
            country: check_optional(problems, ("country", raw.country), |value| {
                value.parse().map_err(TenantSettingsError::Country)
            }),
            default_currency: check_optional(
                problems,
                ("default_currency", raw.default_currency),
                currency_name,
            ),
        }
    }

    /// The settings, if no part was refused.
    fn complete(self) -> Option<TenantSettings> {
        Some(TenantSettings {
            time_zone: self.time_zone?,
            locale: self.locale?,
            date_format: self.date_format?,
            time_format: self.time_format?,
            first_day_of_the_week: self.first_day_of_the_week?,
            country: self.country?,
            default_currency: self.default_currency?,
        })
    }
}

/// `parse(value)` for setting `field`, or `None` with the problem added to `problems`. A value
/// longer than [`MAX_SETTING_LENGTH`] is refused without being parsed.
fn check<T>(
    problems: &mut Vec<TenantSettingsError>,
    (field, value): (&'static str, &str),
    parse: impl FnOnce(&str) -> Result<T, TenantSettingsError>,
) -> Option<T> {
    let length = value.chars().count();
    let parsed = if length > MAX_SETTING_LENGTH {
        Err(TenantSettingsError::TooLong { field, length, limit: MAX_SETTING_LENGTH })
    } else {
        parse(value)
    };
    match parsed {
        Ok(value) => Some(value),
        Err(problem) => {
            problems.push(problem);
            None
        }
    }
}

/// Like [`check`] for an optional setting: `Some(None)` when it is not set (absent, empty or only
/// white space), `None` when it is set and refused.
fn check_optional<T>(
    problems: &mut Vec<TenantSettingsError>,
    (field, value): (&'static str, Option<&str>),
    parse: impl FnOnce(&str) -> Result<T, TenantSettingsError>,
) -> Option<Option<T>> {
    match value.filter(|value| !value.trim().is_empty()) {
        None => Some(None),
        Some(value) => check(problems, (field, value), parse).map(Some),
    }
}

/// A currency's name as a link carries it: no white space around it, no control characters.
fn currency_name(value: &str) -> Result<String, TenantSettingsError> {
    if value.trim() == value && !value.chars().any(char::is_control) {
        Ok(value.to_owned())
    } else {
        Err(TenantSettingsError::DefaultCurrency { value: value.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The migration that creates `tenant_settings` and sets its column defaults.
    const MIGRATION: &str =
        include_str!("../../../erpcraft-db/migrations/20261212090000_tenant_settings.sql");

    fn raw() -> RawTenantSettings<'static> {
        RawTenantSettings {
            time_zone: "America/Chicago",
            locale: "en_us",
            date_format: "mm/dd/yyyy",
            time_format: "HH:mm",
            first_day_of_the_week: "Monday",
            country: Some("us"),
            default_currency: Some("USD"),
        }
    }

    fn problems(raw: &RawTenantSettings<'_>) -> Vec<TenantSettingsError> {
        TenantSettings::from_raw(raw).unwrap_err().problems().to_vec()
    }

    #[test]
    fn should_read_good_settings_into_their_canonical_forms() {
        let settings = TenantSettings::from_raw(&raw()).unwrap();
        assert_eq!(settings.time_zone().as_str(), "America/Chicago");
        assert_eq!(settings.locale().as_str(), "en-US");
        assert_eq!(settings.date_format(), DateFormat::MonthDayYearSlash);
        assert_eq!(settings.time_format(), TimeFormat::HoursMinutes);
        assert_eq!(settings.first_day_of_the_week(), FirstDayOfWeek::Monday);
        assert_eq!(settings.country().map(CountryCode::as_str), Some("US"));
        assert_eq!(settings.default_currency(), Some("USD"));
    }

    #[test]
    fn should_leave_blank_optional_settings_unset() {
        for blank in [None, Some(""), Some("   ")] {
            let settings = TenantSettings::from_raw(&RawTenantSettings {
                country: blank,
                default_currency: blank,
                ..raw()
            })
            .unwrap();
            assert_eq!((settings.country(), settings.default_currency()), (None, None));
        }
    }

    #[test]
    fn should_report_every_problem_at_once_in_field_order() {
        let bad = RawTenantSettings {
            time_zone: "Mars/Olympus_Mons",
            locale: "en-US-u-nu-latn",
            date_format: "yy-mm-dd",
            time_format: "hh:mm a",
            first_day_of_the_week: "Funday",
            country: Some("USA"),
            default_currency: Some(" USD"),
        };
        let fields: Vec<&str> = problems(&bad)
            .iter()
            .map(|problem| match problem {
                TenantSettingsError::TimeZone(_) => "time_zone",
                TenantSettingsError::Locale(_) => "locale",
                TenantSettingsError::DateFormat(_) => "date_format",
                TenantSettingsError::TimeFormat(_) => "time_format",
                TenantSettingsError::FirstDayOfWeek(_) => "first_day_of_the_week",
                TenantSettingsError::Country(_) => "country",
                TenantSettingsError::DefaultCurrency { .. } => "default_currency",
                TenantSettingsError::TooLong { .. } => "too long",
            })
            .collect();
        assert_eq!(
            fields,
            [
                "time_zone",
                "locale",
                "date_format",
                "time_format",
                "first_day_of_the_week",
                "country",
                "default_currency",
            ]
        );
    }

    #[test]
    fn should_carry_the_offending_value_in_each_problem() {
        let bad = RawTenantSettings { date_format: "yy-mm-dd", country: Some("U1"), ..raw() };
        assert_eq!(
            problems(&bad),
            [
                TenantSettingsError::DateFormat(UnknownOption {
                    what: "date format",
                    value: "yy-mm-dd".to_owned(),
                }),
                TenantSettingsError::Country(CountryError::Malformed { value: "U1".to_owned() }),
            ]
        );
    }

    #[test]
    fn should_refuse_a_country_code_iso_does_not_assign() {
        let bad = RawTenantSettings { country: Some("xx"), ..raw() };
        assert_eq!(
            problems(&bad),
            [TenantSettingsError::Country(CountryError::Unassigned { value: "xx".to_owned() })]
        );
    }

    #[test]
    fn should_refuse_an_overlong_value_without_parsing_it() {
        let long = "a".repeat(MAX_SETTING_LENGTH + 1);
        let bad = RawTenantSettings { time_zone: &long, ..raw() };
        assert_eq!(
            problems(&bad),
            [TenantSettingsError::TooLong {
                field: "time_zone",
                length: MAX_SETTING_LENGTH + 1,
                limit: MAX_SETTING_LENGTH,
            }]
        );
    }

    #[test]
    fn should_refuse_a_currency_name_with_control_characters() {
        let bad = RawTenantSettings { default_currency: Some("US\nD"), ..raw() };
        assert_eq!(
            problems(&bad),
            [TenantSettingsError::DefaultCurrency { value: "US\nD".to_owned() }]
        );
    }

    #[test]
    fn should_accept_its_own_defaults_written_out() {
        let defaults = TenantSettings::default();
        let written = RawTenantSettings {
            time_zone: defaults.time_zone().as_str(),
            locale: defaults.locale().as_str(),
            date_format: defaults.date_format().as_str(),
            time_format: defaults.time_format().as_str(),
            first_day_of_the_week: defaults.first_day_of_the_week().as_str(),
            country: None,
            default_currency: None,
        };
        assert_eq!(TenantSettings::from_raw(&written), Ok(defaults));
    }

    #[test]
    fn should_default_to_erpcrafts_values() {
        let defaults = TenantSettings::default();
        assert_eq!(defaults.time_zone().as_str(), "Etc/UTC");
        assert_eq!(defaults.locale().as_str(), "en-US");
        assert_eq!(defaults.date_format().as_str(), "yyyy-mm-dd");
        assert_eq!(defaults.time_format().as_str(), "HH:mm:ss");
        assert_eq!(defaults.first_day_of_the_week().as_str(), "Sunday");
        assert_eq!((defaults.country(), defaults.default_currency()), (None, None));
    }

    #[test]
    fn should_match_the_migrations_column_defaults() {
        let defaults = TenantSettings::default();
        for (column, value) in [
            ("time_zone", defaults.time_zone().as_str()),
            ("locale", defaults.locale().as_str()),
            ("date_format", defaults.date_format().as_str()),
            ("time_format", defaults.time_format().as_str()),
            ("first_day_of_the_week", defaults.first_day_of_the_week().as_str()),
        ] {
            let line = format!("ALTER COLUMN \"{column}\" SET DEFAULT '{value}'");
            assert!(MIGRATION.contains(&line), "the migration lacks: {line}");
        }
        for column in ["country", "default_currency"] {
            let line = format!("ALTER COLUMN \"{column}\" SET DEFAULT");
            assert!(!MIGRATION.contains(&line), "{column} has no default");
        }
    }
}
