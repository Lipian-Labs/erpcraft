// SPDX-License-Identifier: AGPL-3.0-only
//! How a tenant writes dates: the six formats Frappe's System Settings offers, in its order.

use std::fmt;
use std::str::FromStr;

use super::select_option::{SelectOption, UnknownOption};

/// How dates are written. The text forms are Frappe's (`yyyy` the year, `mm` the month, `dd` the
/// day).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DateFormat {
    /// `yyyy-mm-dd` (ISO 8601), ERPCraft's default.
    #[default]
    YearMonthDayDash,
    /// `dd-mm-yyyy`.
    DayMonthYearDash,
    /// `dd/mm/yyyy`.
    DayMonthYearSlash,
    /// `dd.mm.yyyy`.
    DayMonthYearDot,
    /// `mm/dd/yyyy`.
    MonthDayYearSlash,
    /// `mm-dd-yyyy`.
    MonthDayYearDash,
}

impl SelectOption for DateFormat {
    const WHAT: &'static str = "date format";

    const ALL: &'static [Self] = &[
        Self::YearMonthDayDash,
        Self::DayMonthYearDash,
        Self::DayMonthYearSlash,
        Self::DayMonthYearDot,
        Self::MonthDayYearSlash,
        Self::MonthDayYearDash,
    ];

    fn as_str(self) -> &'static str {
        match self {
            Self::YearMonthDayDash => "yyyy-mm-dd",
            Self::DayMonthYearDash => "dd-mm-yyyy",
            Self::DayMonthYearSlash => "dd/mm/yyyy",
            Self::DayMonthYearDot => "dd.mm.yyyy",
            Self::MonthDayYearSlash => "mm/dd/yyyy",
            Self::MonthDayYearDash => "mm-dd-yyyy",
        }
    }
}

impl FromStr for DateFormat {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_option(text)
    }
}

impl fmt::Display for DateFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_offer_frappes_formats_in_its_order() {
        let frappe =
            ["yyyy-mm-dd", "dd-mm-yyyy", "dd/mm/yyyy", "dd.mm.yyyy", "mm/dd/yyyy", "mm-dd-yyyy"];
        assert_eq!(DateFormat::options(), frappe);
    }

    #[test]
    fn should_read_back_every_format_it_writes() {
        for format in DateFormat::ALL {
            assert_eq!(format.as_str().parse::<DateFormat>(), Ok(*format));
        }
    }

    #[test]
    fn should_default_to_iso_8601() {
        assert_eq!(DateFormat::default().as_str(), "yyyy-mm-dd");
    }

    #[test]
    fn should_refuse_a_format_it_does_not_offer() {
        for text in ["", "YYYY-MM-DD", "yyyy/mm/dd", "dd-mm-yy"] {
            assert_eq!(
                text.parse::<DateFormat>(),
                Err(UnknownOption { what: "date format", value: text.to_owned() })
            );
        }
    }
}
