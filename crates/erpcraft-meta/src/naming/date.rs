// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/model/naming.py: determine_consecutive_week_number),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The date a name is written for, and the values of the date tokens.
//!
//! Plain proleptic Gregorian arithmetic on small integers, no time zone and no clock: the caller
//! hands in the date (the posting date, or today in the company's zone), so the same record gives
//! the same name wherever it is written. Every sum here stays far below `u32::MAX` for years up to
//! 9999; the saturating operations only keep clippy's overflow lint quiet.

use super::error::NameError;

/// The largest year a date may have, so `YYYY` is always four digits.
const MAX_YEAR: u16 = 9999;
const MONTHS: u8 = 12;
const DAYS_PER_WEEK: u32 = 7;
const DAYS_PER_YEAR: u32 = 365;
/// ISO 8601 numbers Monday 1 to Sunday 7; this is Thursday, the day that decides a week's year.
const THURSDAY: u32 = 4;
/// Wednesday, which starts a 53-week year when that year is a leap year.
const WEDNESDAY: u32 = 3;
/// The week Frappe gives the last days of December that ISO puts in week 1 of the next year.
const LAST_CONSECUTIVE_WEEK: u32 = 53;
/// Weeks in most years; the others have 53.
const SHORT_YEAR_WEEKS: u32 = 52;
/// ISO 8601's week of a day is `(day of year - weekday + 10) / 7`.
const ISO_WEEK_OFFSET: u32 = 10;
const FEBRUARY: u8 = 2;

/// Days before the first of each month in a common year.
const DAYS_BEFORE_MONTH: [u16; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
/// Days in each month of a common year.
const DAYS_IN_MONTH: [u8; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// A calendar date from 0001-01-01 to 9999-12-31.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesDate {
    year: u16,
    month: u8,
    day: u8,
}

impl SeriesDate {
    /// The date `year`-`month`-`day`.
    ///
    /// # Errors
    /// [`NameError::InvalidDate`] for a year outside 1 to 9999, a month outside 1 to 12, or a day
    /// the month does not have.
    pub fn new(year: u16, month: u8, day: u8) -> Result<Self, NameError> {
        let fits = (1..=MAX_YEAR).contains(&year)
            && (1..=MONTHS).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day);
        if fits {
            Ok(Self { year, month, day })
        } else {
            Err(NameError::InvalidDate { year, month, day })
        }
    }

    /// The year, 1 to 9999.
    pub const fn year(self) -> u16 {
        self.year
    }

    /// The month, 1 to 12.
    pub const fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, from 1.
    pub const fn day(self) -> u8 {
        self.day
    }

    /// The day of the year, 1 to 366 (`strftime`'s `%j`, the `JJJ` token).
    pub fn day_of_year(self) -> u16 {
        let index = usize::from(self.month.saturating_sub(1));
        let before = DAYS_BEFORE_MONTH.get(index).copied().unwrap_or(0);
        let leap_day = u16::from(self.month > FEBRUARY && is_leap(self.year));
        before.saturating_add(leap_day).saturating_add(u16::from(self.day))
    }

    /// The ISO 8601 day of the week: Monday 1 to Sunday 7.
    pub fn weekday(self) -> u32 {
        // 0001-01-01 was a Monday, so the days since then, modulo 7, count from Monday.
        let days = days_before_year(self.year).saturating_add(u32::from(self.day_of_year()));
        (days.saturating_sub(1) % DAYS_PER_WEEK).saturating_add(1)
    }

    /// The week for the `WW` token, 0 to 53: the ISO 8601 week, except that early January days
    /// ISO puts in the previous year's last week give 0 and late December days it puts in the
    /// next year's week 1 give 53, so the week never goes backwards within a year (Frappe's
    /// `determine_consecutive_week_number`).
    pub fn consecutive_week(self) -> u32 {
        // ISO 8601: the week holding this day's Thursday. Never below 0 nor above 53: the
        // smallest numerator is 1 - 7 + 10 and the largest 366 - 1 + 10.
        let numerator = u32::from(self.day_of_year())
            .saturating_add(ISO_WEEK_OFFSET)
            .saturating_sub(self.weekday());
        let week = numerator / DAYS_PER_WEEK;
        if week > weeks_in_year(self.year) { LAST_CONSECUTIVE_WEEK } else { week }
    }
}

/// `true` for a Gregorian leap year.
fn is_leap(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in_month(year: u16, month: u8) -> u8 {
    let index = usize::from(month.saturating_sub(1));
    let days = DAYS_IN_MONTH.get(index).copied().unwrap_or(0);
    if month == FEBRUARY && is_leap(year) { days.saturating_add(1) } else { days }
}

/// Days from 0001-01-01 to the first of January of `year`.
fn days_before_year(year: u16) -> u32 {
    let previous = u32::from(year.saturating_sub(1));
    let leap_days = (previous / 4).saturating_sub(previous / 100).saturating_add(previous / 400);
    previous.saturating_mul(DAYS_PER_YEAR).saturating_add(leap_days)
}

/// 53 when the year starts on a Thursday, or on a Wednesday in a leap year; 52 otherwise.
fn weeks_in_year(year: u16) -> u32 {
    let first_weekday = (days_before_year(year) % DAYS_PER_WEEK).saturating_add(1);
    let long = first_weekday == THURSDAY || (first_weekday == WEDNESDAY && is_leap(year));
    if long { LAST_CONSECUTIVE_WEEK } else { SHORT_YEAR_WEEKS }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u16, month: u8, day: u8) -> SeriesDate {
        SeriesDate::new(year, month, day).unwrap()
    }

    #[test]
    fn refuses_what_is_not_a_date() {
        for (year, month, day) in
            [(0, 1, 1), (10_000, 1, 1), (2026, 0, 1), (2026, 13, 1), (2026, 2, 29), (2026, 4, 31)]
        {
            assert_eq!(
                SeriesDate::new(year, month, day),
                Err(NameError::InvalidDate { year, month, day })
            );
        }
        assert!(SeriesDate::new(2024, 2, 29).is_ok());
        assert!(SeriesDate::new(2000, 2, 29).is_ok());
        assert!(SeriesDate::new(1900, 2, 29).is_err());
    }

    #[test]
    fn counts_the_day_of_the_year() {
        assert_eq!(date(2026, 1, 1).day_of_year(), 1);
        assert_eq!(date(2026, 3, 1).day_of_year(), 60);
        assert_eq!(date(2024, 3, 1).day_of_year(), 61);
        assert_eq!(date(2026, 12, 31).day_of_year(), 365);
        assert_eq!(date(2024, 12, 31).day_of_year(), 366);
    }

    /// Weekdays from a calendar: 2026-12-10 is a Thursday, 2000-01-01 a Saturday, 0001-01-01 a
    /// Monday (proleptic Gregorian).
    #[test]
    fn knows_the_weekday() {
        assert_eq!(date(2026, 12, 10).weekday(), 4);
        assert_eq!(date(2000, 1, 1).weekday(), 6);
        assert_eq!(date(1, 1, 1).weekday(), 1);
        assert_eq!(date(2024, 12, 29).weekday(), 7);
    }

    /// ISO weeks from a calendar, and Frappe's two adjustments at the ends of the year.
    #[test]
    fn numbers_weeks_without_going_backwards() {
        // 2026 starts on a Thursday: 1 January is in week 1, and the year has 53 weeks.
        assert_eq!(date(2026, 1, 1).consecutive_week(), 1);
        assert_eq!(date(2026, 12, 31).consecutive_week(), 53);
        // 2027-01-01 (a Friday) is in ISO week 53 of 2026: Frappe gives 0.
        assert_eq!(date(2027, 1, 1).consecutive_week(), 0);
        assert_eq!(date(2027, 1, 4).consecutive_week(), 1);
        // 2024-12-30 (a Monday) is in ISO week 1 of 2025: Frappe gives 53.
        assert_eq!(date(2024, 12, 30).consecutive_week(), 53);
        assert_eq!(date(2024, 12, 29).consecutive_week(), 52);
        assert_eq!(date(2026, 12, 10).consecutive_week(), 50);
    }
}
