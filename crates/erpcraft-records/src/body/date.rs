// SPDX-License-Identifier: AGPL-3.0-only
//! ISO 8601 calendar dates as a body carries them: exactly `YYYY-MM-DD`, a real day of the
//! Gregorian calendar, years 0001 to 9999. One spelling per day, so a date read back from the
//! database (`to_char(…, 'YYYY-MM-DD')`) compares equal to the one written.

/// Length of `YYYY-MM-DD`.
const DATE_LENGTH: usize = 10;

/// Months with 31 days.
const LONG_MONTHS: [u32; 7] = [1, 3, 5, 7, 8, 10, 12];

/// Months with 30 days.
const SHORT_MONTHS: [u32; 4] = [4, 6, 9, 11];

/// February.
const FEBRUARY: u32 = 2;

/// `true` if `text` is a calendar date written `YYYY-MM-DD`.
pub(crate) fn is_iso_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != DATE_LENGTH {
        return false;
    }
    let parts = (
        number(bytes.get(0..4)),
        bytes.get(4),
        number(bytes.get(5..7)),
        bytes.get(7),
        number(bytes.get(8..10)),
    );
    let (Some(year), Some(b'-'), Some(month), Some(b'-'), Some(day)) = parts else {
        return false;
    };
    year >= 1 && day >= 1 && days_in_month(year, month).is_some_and(|days| day <= days)
}

/// The number written by `digits`, if they are all ASCII digits.
fn number(digits: Option<&[u8]>) -> Option<u32> {
    digits?.iter().try_fold(0_u32, |total, byte| {
        let digit = u32::from(byte.checked_sub(b'0').filter(|digit| *digit <= 9)?);
        total.checked_mul(10)?.checked_add(digit)
    })
}

/// How many days `month` of `year` has; `None` for a month that is not 1 to 12.
fn days_in_month(year: u32, month: u32) -> Option<u32> {
    if LONG_MONTHS.contains(&month) {
        Some(31)
    } else if SHORT_MONTHS.contains(&month) {
        Some(30)
    } else if month == FEBRUARY {
        Some(if is_leap_year(year) { 29 } else { 28 })
    } else {
        None
    }
}

/// Gregorian leap years: every fourth year, but not centuries unless divisible by 400.
fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_real_days() {
        for text in ["2026-12-11", "0001-01-01", "9999-12-31", "2024-02-29", "2000-02-29"] {
            assert!(is_iso_date(text), "{text}");
        }
    }

    #[test]
    fn refuses_days_the_calendar_lacks() {
        // 1900 is a century not divisible by 400, so not a leap year; 2026 is not divisible by 4.
        for text in ["1900-02-29", "2026-02-29", "2026-04-31", "2026-13-01", "2026-00-10"] {
            assert!(!is_iso_date(text), "{text}");
        }
        assert!(!is_iso_date("0000-01-01"));
        assert!(!is_iso_date("2026-12-00"));
    }

    #[test]
    fn refuses_other_spellings() {
        for text in ["2026-1-11", "2026/12/11", "26-12-11", "2026-12-11T00:00", "+026-12-11", ""] {
            assert!(!is_iso_date(text), "{text}");
        }
    }
}
