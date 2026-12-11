// SPDX-License-Identifier: AGPL-3.0-only
//! ISO 8601 times for the sign-in responses (`2026-01-15T09:30:00Z`), from erpcraft-auth's
//! microsecond timestamps. The calendar is jiff's; nothing here counts days by hand.

use erpcraft_auth::clock::Timestamp;

use crate::respond::ServerError;

/// Microseconds in a second.
const MICROS_PER_SECOND: i64 = 1_000_000;

/// The format of every time the API writes: UTC, whole seconds.
const ISO_8601_UTC: &str = "%Y-%m-%dT%H:%M:%SZ";

/// `time` in UTC to the second, the fraction cut off (an expiry is then never later than the
/// real one).
///
/// # Errors
/// [`ServerError::TimeOutOfRange`], with jiff's error as its source, for a time outside jiff's
/// range (years -9999 to 9999).
pub(crate) fn iso_8601(time: Timestamp) -> Result<String, ServerError> {
    let seconds = time
        .unix_micros()
        .checked_div_euclid(MICROS_PER_SECOND)
        .ok_or(ServerError::Internal("a timestamp could not be divided into seconds"))?;
    let instant = jiff::Timestamp::from_second(seconds).map_err(ServerError::TimeOutOfRange)?;
    Ok(instant.strftime(ISO_8601_UTC).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_in_utc_to_the_second() {
        // 2026-01-15T09:30:00Z: 56 years from 1970 with 14 leap days is 20 454 days to
        // 2026-01-01, plus 14 days is 20 468 days, times 86 400 s, plus 9.5 h (34 200 s):
        // 1 768 469 400 s. The 123 456 µs are cut off.
        let time = Timestamp::from_unix_micros(1_768_469_400_123_456);
        assert_eq!(iso_8601(time).unwrap(), "2026-01-15T09:30:00Z");
        assert_eq!(iso_8601(Timestamp::UNIX_EPOCH).unwrap(), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn a_time_just_before_the_epoch_rounds_down() {
        let time = Timestamp::from_unix_micros(-1);
        assert_eq!(iso_8601(time).unwrap(), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn a_time_outside_the_calendar_is_an_error_not_a_panic_and_keeps_its_cause() {
        let error = iso_8601(Timestamp::from_unix_micros(i64::MAX)).unwrap_err();
        assert!(matches!(error, ServerError::TimeOutOfRange(_)), "{error:?}");
        assert!(std::error::Error::source(&error).is_some());
    }
}
