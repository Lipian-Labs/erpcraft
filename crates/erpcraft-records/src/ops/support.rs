// SPDX-License-Identifier: AGPL-3.0-only
//! What the operations share: turning a list of field details into an error, a stored record's
//! name for its audit row, and a loaded record as the caller is given it.

use erpcraft_api::{ErrorDetail, Record};

use crate::error::RecordError;
use crate::scope::Stored;
use crate::store::Loaded;

/// `loaded`, the record `id` (`None` for a single record type's), as the caller is given it.
///
/// # Errors
/// As `Stamp::version`.
pub(crate) fn stored(id: Option<i64>, loaded: Loaded) -> Result<Stored, RecordError> {
    Ok(Stored { id, version: loaded.stamp.version()?, record: loaded.record })
}

/// `Ok` when `details` is empty, else [`RecordError::Invalid`] with them.
pub(super) fn invalid_if_any(details: Vec<ErrorDetail>) -> Result<(), RecordError> {
    if details.is_empty() { Ok(()) } else { Err(RecordError::Invalid(details)) }
}

/// A stored record's name, as its audit row is given it; empty for a single record type's
/// record, which has none.
pub(super) fn record_name(record: &Record) -> String {
    record.get("name").and_then(|name| name.as_str()).unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_record_without_a_name_has_an_empty_one() {
        let Some(named) = json!({"name": "Acme"}).as_object().cloned() else { panic!() };
        assert_eq!(record_name(&named), "Acme");
        assert_eq!(record_name(&Record::new()), "");
        assert!(invalid_if_any(Vec::new()).is_ok());
    }
}
