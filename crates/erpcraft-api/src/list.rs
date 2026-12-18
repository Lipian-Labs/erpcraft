// SPDX-License-Identifier: AGPL-3.0-only
//! A list's query string: `?cursor=…&limit=…&filters=…`, each optional.
//!
//! `filters` (#131) is one parameter holding the JSON array of [`FieldFilter`]s, URL-encoded:
//! the same value a change-feed list subscription carries (`crate::Target::List`), so a list
//! screen reads its rows and watches them with one description. A GET has no body, and one JSON
//! value keeps each filter's value typed (a number, a string, `true`, `null`), which repeated
//! `key=value` pairs would not. The decoded text is at most [`MAX_FILTERS_LENGTH`] bytes; the
//! number of filters and of values is capped as for a subscription (`crate::MAX_FILTERS`,
//! `crate::MAX_FILTER_VALUES`), checked by the server with the fields and their types.
//!
//! ```text
//! filters=[{"field":"tax_id","op":"eq","value":"OPEN"}]     (before URL encoding)
//! ```

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::feed_filter::FieldFilter;

/// Records in a page when the query names no limit.
pub const DEFAULT_LIMIT: u32 = 20;

/// The most records one page holds; a larger `limit` is refused, not cut down.
pub const MAX_LIMIT: u32 = 100;

/// The longest `filters` parameter read, in bytes of JSON once decoded: room for the most
/// filters a list takes with short values, and well inside any server's limit on a URI.
pub const MAX_FILTERS_LENGTH: usize = 16 * 1024;

/// The query of a list. Records come in id order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListQuery {
    /// Where the page starts: `meta.cursor` of the page before. Opaque to the client. It is the
    /// place after the last record of that page whatever the filters: send it with the same
    /// filters to read on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// How many records at most, from 1 to [`MAX_LIMIT`]; [`DEFAULT_LIMIT`] when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Conditions every record listed meets, all of them; empty for every record the caller
    /// may read. Travels as one `filters` parameter holding their JSON array. A record's
    /// history takes none.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "write_filters",
        deserialize_with = "read_filters"
    )]
    pub filters: Vec<FieldFilter>,
}

impl ListQuery {
    /// The first page of the records that meet every one of `filters`.
    pub fn filtered(filters: Vec<FieldFilter>) -> Self {
        Self { filters, ..Self::default() }
    }

    /// The `filters` parameter's value: the filters' JSON array, before URL encoding; `None`
    /// when there are none.
    ///
    /// # Errors
    /// [`serde_json::Error`] if a filter can't be written as JSON, which no [`FieldFilter`]
    /// built from JSON values can cause.
    pub fn filters_param(&self) -> Result<Option<String>, serde_json::Error> {
        if self.filters.is_empty() {
            return Ok(None);
        }
        serde_json::to_string(&self.filters).map(Some)
    }
}

/// Writes the filters as one string, their JSON array.
fn write_filters<S: Serializer>(
    filters: &[FieldFilter],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let text = serde_json::to_string(filters).map_err(serde::ser::Error::custom)?;
    serializer.serialize_str(&text)
}

/// Reads the filters from one string holding their JSON array, at most [`MAX_FILTERS_LENGTH`]
/// bytes.
fn read_filters<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<FieldFilter>, D::Error> {
    let text = String::deserialize(deserializer)?;
    if text.len() > MAX_FILTERS_LENGTH {
        return Err(serde::de::Error::custom(format!(
            "filters is longer than {MAX_FILTERS_LENGTH} bytes"
        )));
    }
    serde_json::from_str(&text).map_err(|_| {
        serde::de::Error::custom("filters is not a JSON array of {field, op, value} filters")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn filters_travel_as_one_json_array_in_a_string() {
        let query = ListQuery::filtered(vec![FieldFilter::eq("tax_id", "OPEN")]);
        let written = serde_json::to_value(&query).unwrap();
        let array = r#"[{"field":"tax_id","op":"eq","value":"OPEN"}]"#;
        assert_eq!(written, json!({ "filters": array }));
        assert_eq!(query.filters_param().unwrap().as_deref(), Some(array));
        let read: ListQuery = serde_json::from_value(written).unwrap();
        assert_eq!(read, query);
    }

    #[test]
    fn no_filters_write_no_parameter_and_none_read_as_empty() {
        assert_eq!(serde_json::to_value(ListQuery::default()).unwrap(), json!({}));
        assert_eq!(ListQuery::default().filters_param().unwrap(), None);
        let read: ListQuery = serde_json::from_value(json!({ "limit": 5 })).unwrap();
        assert!(read.filters.is_empty());
    }

    #[test]
    fn filters_that_are_not_a_short_json_array_of_filters_do_not_read() {
        let long = format!("[{}]", " ".repeat(MAX_FILTERS_LENGTH));
        let unknown_op = r#"[{"field":"abbr","op":"like","value":"A%"}]"#;
        for bad in ["", "{}", "[1]", unknown_op, long.as_str()] {
            let read = serde_json::from_value::<ListQuery>(json!({ "filters": bad }));
            assert!(read.is_err(), "{bad:?}");
        }
    }
}
