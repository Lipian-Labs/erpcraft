// SPDX-License-Identifier: AGPL-3.0-only
//! How a tenant writes times of day: the two formats Frappe's System Settings offers, with its
//! default.

use std::fmt;
use std::str::FromStr;

use super::select_option::{SelectOption, UnknownOption};

/// How times of day are written, always on the 24-hour clock (`HH` the hour, `mm` the minute,
/// `ss` the second).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TimeFormat {
    /// `HH:mm:ss`, Frappe's default and ERPCraft's.
    #[default]
    HoursMinutesSeconds,
    /// `HH:mm`.
    HoursMinutes,
}

impl SelectOption for TimeFormat {
    const WHAT: &'static str = "time format";

    const ALL: &'static [Self] = &[Self::HoursMinutesSeconds, Self::HoursMinutes];

    fn as_str(self) -> &'static str {
        match self {
            Self::HoursMinutesSeconds => "HH:mm:ss",
            Self::HoursMinutes => "HH:mm",
        }
    }
}

impl FromStr for TimeFormat {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_option(text)
    }
}

impl fmt::Display for TimeFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_offer_frappes_formats_with_its_default_first() {
        assert_eq!(TimeFormat::options(), ["HH:mm:ss", "HH:mm"]);
        assert_eq!(TimeFormat::default().as_str(), "HH:mm:ss");
    }

    #[test]
    fn should_read_back_every_format_it_writes() {
        for format in TimeFormat::ALL {
            assert_eq!(format.as_str().parse::<TimeFormat>(), Ok(*format));
        }
    }

    #[test]
    fn should_refuse_a_format_it_does_not_offer() {
        for text in ["", "hh:mm", "HH:mm:ss.SSS", "h:mm a"] {
            assert_eq!(
                text.parse::<TimeFormat>(),
                Err(UnknownOption { what: "time format", value: text.to_owned() })
            );
        }
    }
}
