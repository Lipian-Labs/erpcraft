// SPDX-License-Identifier: AGPL-3.0-only
//! The time: [`UnixTime`], the [`Clock`] a client reads it from, and the two ways directories
//! write a time (LDAP's GeneralizedTime, Active Directory's 100 ns intervals since 1601).

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnixTime(i64);

impl UnixTime {
    /// The time `seconds` after the Unix epoch (before it, if negative).
    pub const fn from_secs(seconds: i64) -> Self {
        Self(seconds)
    }

    /// Seconds since the Unix epoch.
    pub const fn as_secs(self) -> i64 {
        self.0
    }
}

/// Where a client reads the time: the system's clock, or a time a test sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Clock {
    /// The system's clock.
    #[default]
    System,
    /// Always this time.
    Fixed(UnixTime),
}

impl Clock {
    /// The time now, or `None` when the system's clock is before 1970 or beyond what fits.
    pub fn now(self) -> Option<UnixTime> {
        match self {
            Self::Fixed(time) => Some(time),
            Self::System => {
                let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
                i64::try_from(since.as_secs()).ok().map(UnixTime)
            }
        }
    }
}

/// Seconds from 1601-01-01 (Active Directory's epoch) to 1970-01-01.
const SECS_1601_TO_1970: i64 = 11_644_473_600;

/// Active Directory's intervals in a second: it counts in 100 ns.
const INTERVALS_PER_SEC: i64 = 10_000_000;

/// What an Active Directory time such as `accountExpires` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileTime {
    /// 0 or the largest value: no end.
    Never,
    /// This moment.
    At(UnixTime),
}

/// An Active Directory time, written in decimal; `None` if it is not one.
pub(crate) fn file_time(text: &str) -> Option<FileTime> {
    let intervals: i64 = text.trim().parse().ok()?;
    if intervals == 0 || intervals == i64::MAX {
        return Some(FileTime::Never);
    }
    if intervals < 0 {
        return None;
    }
    let seconds = intervals.checked_div(INTERVALS_PER_SEC)?.checked_sub(SECS_1601_TO_1970)?;
    Some(FileTime::At(UnixTime(seconds)))
}

const SECS_PER_MINUTE: i64 = 60;
const SECS_PER_HOUR: i64 = 3_600;
const SECS_PER_DAY: i64 = 86_400;

/// A GeneralizedTime (RFC 4517): `YYYYMMDDHH[MM[SS]][.fraction](Z|+HH[MM]|-HH[MM])`, to the
/// second, the fraction being of the last unit given; `None` if it is not one.
pub(crate) fn generalized_time(text: &str) -> Option<UnixTime> {
    let mut reader = Digits(text.as_bytes());
    let year = reader.number(4)?;
    let (month, day, hour) = (reader.number(2)?, reader.number(2)?, reader.number(2)?);
    let minute = reader.optional_number()?;
    let second = if minute.is_some() { reader.optional_number()? } else { None };
    let unit = match (minute, second) {
        (None, _) => SECS_PER_HOUR,
        (Some(_), None) => SECS_PER_MINUTE,
        (Some(_), Some(_)) => 1,
    };
    let fraction = reader.fraction_of(unit)?;
    let offset = reader.offset()?;
    if !reader.0.is_empty() || !is_date(year, month, day) {
        return None;
    }
    let (minute, second) = (minute.unwrap_or(0), second.unwrap_or(0));
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let in_day =
        hour.checked_mul(SECS_PER_HOUR)?.checked_add(minute.checked_mul(SECS_PER_MINUTE)?)?;
    let in_day = in_day.checked_add(second)?.checked_add(fraction)?;
    let local = days.checked_mul(SECS_PER_DAY)?.checked_add(in_day)?;
    local.checked_sub(offset).map(UnixTime)
}

/// The rest of a time being read.
struct Digits<'a>(&'a [u8]);

impl Digits<'_> {
    /// The next `count` digits as a number.
    fn number(&mut self, count: usize) -> Option<i64> {
        let (digits, rest) = self.0.split_at_checked(count)?;
        let mut value: i64 = 0;
        for digit in digits {
            if !digit.is_ascii_digit() {
                return None;
            }
            value = value.checked_mul(10)?.checked_add(i64::from(digit.checked_sub(b'0')?))?;
        }
        self.0 = rest;
        Some(value)
    }

    /// Two more digits if they come next; `Some(None)` if they don't.
    fn optional_number(&mut self) -> Option<Option<i64>> {
        if self.0.first().is_some_and(u8::is_ascii_digit) {
            self.number(2).map(Some)
        } else {
            Some(None)
        }
    }

    /// The whole seconds in a fraction of `unit` seconds, 0 without one; `None` for a point with no
    /// digit after it. Exact however many digits there are: multiplied by hand, from the last
    /// digit to the first, where what is left over after each never changes the whole seconds.
    fn fraction_of(&mut self, unit: i64) -> Option<i64> {
        let [b'.' | b',', rest @ ..] = self.0 else {
            return Some(0);
        };
        let count = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        if count == 0 {
            return None;
        }
        let (digits, rest) = rest.split_at_checked(count)?;
        self.0 = rest;
        digits.iter().rev().try_fold(0_i64, |carried, digit| {
            let value = i64::from(digit.checked_sub(b'0')?);
            value.checked_mul(unit)?.checked_add(carried)?.checked_div(10)
        })
    }

    /// The offset from UTC in seconds: `Z`, or `+HH`, `+HHMM`, `-HH`, `-HHMM` (local time ahead of
    /// UTC is positive).
    fn offset(&mut self) -> Option<i64> {
        let (&sign, rest) = self.0.split_first()?;
        self.0 = rest;
        if sign == b'Z' {
            return Some(0);
        }
        let (hours, minutes) = (self.number(2)?, self.optional_number()?.unwrap_or(0));
        if hours > 23 || minutes > 59 {
            return None;
        }
        let seconds =
            hours.checked_mul(SECS_PER_HOUR)?.checked_add(minutes.checked_mul(SECS_PER_MINUTE)?)?;
        match sign {
            b'+' => Some(seconds),
            b'-' => seconds.checked_neg(),
            _ => None,
        }
    }
}

/// Whether `year`-`month`-`day` is a day of the Gregorian calendar.
fn is_date(year: i64, month: i64, day: i64) -> bool {
    let is_leap =
        (year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0) || year.rem_euclid(400) == 0;
    let last = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=last).contains(&day)
}

/// Days from 1970-01-01 to `year`-`month`-`day` (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let year = if month <= 2 { year.checked_sub(1)? } else { year };
    let era = year.checked_div_euclid(400)?;
    let year_of_era = year.checked_sub(era.checked_mul(400)?)?;
    let shifted_month = if month > 2 { month.checked_sub(3)? } else { month.checked_add(9)? };
    let day_of_year = shifted_month
        .checked_mul(153)?
        .checked_add(2)?
        .checked_div(5)?
        .checked_add(day)?
        .checked_sub(1)?;
    let day_of_era = year_of_era
        .checked_mul(365)?
        .checked_add(year_of_era.checked_div(4)?)?
        .checked_sub(year_of_era.checked_div(100)?)?
        .checked_add(day_of_year)?;
    era.checked_mul(146_097)?.checked_add(day_of_era)?.checked_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generalized_times_are_read_to_the_second() {
        for (text, seconds) in [
            ("19700101000000Z", 0),
            ("20261215093000Z", 1_797_327_000),
            ("20261215093000.5Z", 1_797_327_000),
            ("20261215093000,123Z", 1_797_327_000),
            ("202612150930Z", 1_797_327_000),
            ("2026121509Z", 1_797_325_200),
            ("2026121509.5Z", 1_797_327_000),
            ("202612150930.5Z", 1_797_327_030),
            ("2026121509,50000000000000Z", 1_797_327_000),
            // One second is 0.00027777... of an hour: just over it, and just under.
            ("1970010100.000277777778Z", 1),
            ("1970010100.000277777777Z", 0),
            ("1970010100.00027777777777777777777777777778Z", 1),
            ("197001010000.01666666666666666666666666666667Z", 1),
            ("20261215113000+02", 1_797_327_000),
            ("20261215043000-05", 1_797_327_000),
            ("20261215113000+0200", 1_797_327_000),
            ("20261215043000-0500", 1_797_327_000),
            ("20240229000000Z", 1_709_164_800),
            ("19691231235959Z", -1),
        ] {
            assert_eq!(generalized_time(text), Some(UnixTime(seconds)), "{text}");
        }
    }

    #[test]
    fn what_is_not_a_generalized_time_is_refused() {
        for text in [
            "",
            "2026",
            "20261215093000",
            "20261315093000Z",
            "20261232093000Z",
            "20230229000000Z",
            "20261215243000Z",
            "20261215096000Z",
            "20261215093000+2400",
            "20261215093000+020",
            "20261215093000.Z",
            "20261215093000Zjunk",
            "2026121509300Z",
            "２０２６1215093000Z",
            "20261215093000 Z",
        ] {
            assert_eq!(generalized_time(text), None, "{text:?}");
        }
    }

    #[test]
    fn active_directory_times_count_from_1601() {
        assert_eq!(file_time("0"), Some(FileTime::Never));
        assert_eq!(file_time("9223372036854775807"), Some(FileTime::Never));
        assert_eq!(file_time("116444736000000000"), Some(FileTime::At(UnixTime(0))));
        assert_eq!(file_time("134101716000000000"), Some(FileTime::At(UnixTime(1_765_698_000))));
        for text in ["", "-1", "never", "1.5", "99999999999999999999"] {
            assert_eq!(file_time(text), None, "{text}");
        }
    }

    #[test]
    fn a_fixed_clock_says_its_time() {
        assert_eq!(Clock::Fixed(UnixTime(42)).now(), Some(UnixTime(42)));
        assert!(Clock::System.now().is_some_and(|now| now.as_secs() > 1_700_000_000));
    }
}
