// SPDX-License-Identifier: AGPL-3.0-only
//! The day a tenant's weeks start on, for calendars and weekly reports: Frappe's System Settings
//! options and default.

use std::fmt;
use std::str::FromStr;

use super::select_option::{SelectOption, UnknownOption};

/// The first day of the week.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FirstDayOfWeek {
    /// Sunday, Frappe's default and ERPCraft's.
    #[default]
    Sunday,
    /// Monday (ISO 8601's first day).
    Monday,
    /// Tuesday.
    Tuesday,
    /// Wednesday.
    Wednesday,
    /// Thursday.
    Thursday,
    /// Friday.
    Friday,
    /// Saturday.
    Saturday,
}

impl SelectOption for FirstDayOfWeek {
    const WHAT: &'static str = "first day of the week";

    const ALL: &'static [Self] = &[
        Self::Sunday,
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::Sunday => "Sunday",
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
        }
    }
}

impl FromStr for FirstDayOfWeek {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_option(text)
    }
}

impl fmt::Display for FirstDayOfWeek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_offer_the_seven_days_from_sunday() {
        let days = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
        assert_eq!(FirstDayOfWeek::options(), days);
        assert_eq!(FirstDayOfWeek::default(), FirstDayOfWeek::Sunday);
    }

    #[test]
    fn should_read_back_every_day_it_writes() {
        for day in FirstDayOfWeek::ALL {
            assert_eq!(day.as_str().parse::<FirstDayOfWeek>(), Ok(*day));
        }
    }

    #[test]
    fn should_refuse_a_day_it_does_not_know() {
        for text in ["", "sunday", "Sun", "Funday"] {
            assert_eq!(
                text.parse::<FirstDayOfWeek>(),
                Err(UnknownOption { what: "first day of the week", value: text.to_owned() })
            );
        }
    }
}
