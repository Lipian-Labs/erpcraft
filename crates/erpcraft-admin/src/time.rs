// SPDX-License-Identifier: AGPL-3.0-only
//! How a result line shows a stored time.

use erpcraft_auth::clock::Timestamp;

use crate::error::AdminError;

/// ISO 8601, UTC, whole seconds.
const ISO_8601_UTC: &str = "%Y-%m-%dT%H:%M:%SZ";

/// `time` in UTC to the second, the fraction cut off.
///
/// # Errors
/// [`AdminError::TimeOutOfRange`] for a time outside the calendar.
pub(crate) fn iso_8601(time: Timestamp) -> Result<String, AdminError> {
    let instant = jiff::Timestamp::from_microsecond(time.unix_micros())
        .map_err(AdminError::TimeOutOfRange)?;
    Ok(instant.strftime(ISO_8601_UTC).to_string())
}
