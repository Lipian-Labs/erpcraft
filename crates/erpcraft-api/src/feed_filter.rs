// SPDX-License-Identifier: AGPL-3.0-only
//! The filters of a change-feed list subscription ([`crate::Target::List`], #49): conditions on
//! a record's own fields, all of which must hold, so a screen showing "open orders" is sent only
//! changes to the rows it shows.
//!
//! A filter names a field of the record type and compares the field's value, as a read of the
//! record returns it (a link by the target's name, money as a decimal string, a date as
//! `YYYY-MM-DD`), with JSON values: `eq` (equal), `ne` (not equal) or `in` (equal to one of a
//! list). A missing value and `null` are the same. A table field and a sensitive field can't be
//! filtered on; the server refuses the subscription with `BAD_REQUEST`.
//!
//! ```json
//! {"kind": "list", "path": "companies",
//!  "filters": [{"field": "country", "op": "eq", "value": "Spain"},
//!              {"field": "abbr", "op": "in", "value": ["AC", "BC"]}]}
//! ```

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most filters one list subscription may carry.
pub const MAX_FILTERS: usize = 16;

/// The most values an `in` filter may list.
pub const MAX_FILTER_VALUES: usize = 100;

/// One condition on a record's field.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FieldFilter {
    /// The field's name, as in the record's JSON.
    pub field: String,
    /// How the field's value is compared with `value`.
    pub op: FilterOp,
    /// The value compared with: a string, a number, `true`, `false` or `null`; for
    /// [`FilterOp::In`], an array of those, at most [`MAX_FILTER_VALUES`].
    pub value: Value,
}

/// How a [`FieldFilter`] compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    /// The field holds `value`.
    Eq,
    /// The field does not hold `value`.
    Ne,
    /// The field holds one of the values `value` lists.
    In,
}

impl FieldFilter {
    /// A filter that holds when `field` holds `value`.
    pub fn eq(field: &str, value: impl Into<Value>) -> Self {
        Self { field: field.to_owned(), op: FilterOp::Eq, value: value.into() }
    }

    /// A filter that holds when `field` does not hold `value`.
    pub fn ne(field: &str, value: impl Into<Value>) -> Self {
        Self { field: field.to_owned(), op: FilterOp::Ne, value: value.into() }
    }

    /// A filter that holds when `field` holds one of `values`.
    pub fn one_of(field: &str, values: Vec<Value>) -> Self {
        Self { field: field.to_owned(), op: FilterOp::In, value: Value::Array(values) }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_filter_is_the_field_the_op_and_the_value() {
        let filter = FieldFilter::eq("country", "Spain");
        assert_eq!(
            serde_json::to_value(&filter).unwrap(),
            json!({"field": "country", "op": "eq", "value": "Spain"})
        );
        let read: FieldFilter =
            serde_json::from_value(json!({"field": "abbr", "op": "in", "value": ["AC", "BC"]}))
                .unwrap();
        assert_eq!(read, FieldFilter::one_of("abbr", vec![json!("AC"), json!("BC")]));
        assert_eq!(FieldFilter::ne("tax_id", Value::Null).op, FilterOp::Ne);
    }

    #[test]
    fn an_unknown_op_does_not_read() {
        let unknown = json!({"field": "abbr", "op": "like", "value": "A%"});
        assert!(serde_json::from_value::<FieldFilter>(unknown).is_err());
    }
}
