// SPDX-License-Identifier: AGPL-3.0-only
//! Field filters (`erpcraft_api::FieldFilter`), checked by one set of rules for a list
//! (`Records::list`, #131) and for a change-feed list subscription (#49), so a list screen and
//! its subscription are described by one value.
//!
//! - **Which fields.** Every field of the record type but table fields and sensitive ones
//!   ([`Filterable::of`]).
//! - **Which values.** A field is compared as a read of the record gives it: `eq` and `ne` take
//!   one value, `in` an array of 1 to `erpcraft_api::MAX_FILTER_VALUES`. Each value is `null`
//!   (no value) or of the field's type as it travels: a string for a data, text or select field
//!   and for a link (the linked record's name); a whole number for an int field; a decimal
//!   string of minor units for money, written as a read writes it (`"1050"`, `"-7"`, `"0"`: no
//!   `+`, no leading zero, no `"-0"`); `YYYY-MM-DD` for a date; `true` or `false` for a check
//!   field, which is never empty, so never `null`. At most `erpcraft_api::MAX_FILTERS` filters.
//! - **Checked before anything is read.** Anything else is refused as a [`BadFilter`].
//! - **Applied two ways.** [`Filter::holds_in`] matches a record as read (the feed); the list
//!   turns the same filters into SQL (`crate::sql::filter`), with the same meaning: a missing
//!   value is `null`, `ne` holds for a record with no value, and every filter must hold.

use std::collections::BTreeMap;

use erpcraft_api::{FieldFilter, FilterOp, MAX_FILTER_VALUES, MAX_FILTERS, Record};
use erpcraft_meta::{FieldKind, RecordType};
use serde_json::Value;

use crate::body::is_iso_date;

/// What type a filtered field's values have, as they travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    /// Data, text and select fields, and links (the target's name).
    Text,
    /// Int fields.
    Int,
    /// Money: a decimal string of minor units.
    Money,
    /// Check fields.
    Bool,
    /// Date fields.
    Date,
}

/// The fields of one record type a filter may name, with the type of their values.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filterable {
    fields: BTreeMap<String, ValueKind>,
}

/// One checked condition on a record's field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub(crate) field: String,
    pub(crate) test: Test,
}

/// How a [`Filter`] compares; every value fits the field's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Test {
    /// The field holds the value (`null`: holds none).
    Eq(Value),
    /// The field does not hold the value (`null`: holds one).
    Ne(Value),
    /// The field holds one of the values (`null` among them: or holds none).
    In(Vec<Value>),
}

/// Why filters were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadFilter {
    /// More than `erpcraft_api::MAX_FILTERS`.
    TooMany,
    /// A field the record type lacks, a table field or a sensitive one.
    Field,
    /// An `eq` or `ne` whose value is an array or an object.
    NotAScalar,
    /// An `in` whose value is not an array of 1 to `erpcraft_api::MAX_FILTER_VALUES` scalars.
    NotAList,
    /// A value that is not of the field's type as it travels.
    WrongType,
}

impl BadFilter {
    /// What the client is told: names no value it sent.
    pub fn message(self) -> String {
        match self {
            Self::TooMany => format!("A list takes at most {MAX_FILTERS} filters."),
            Self::Field => "A filter names a field this record type does not have, or one that \
                            can't be filtered on (a table field or a secret)."
                .to_owned(),
            Self::NotAScalar => "An eq or ne filter compares with one value: a string, a number, \
                                 true, false or null."
                .to_owned(),
            Self::NotAList => format!(
                "An in filter compares with an array of 1 to {MAX_FILTER_VALUES} values, each a \
                 string, a number, true, false or null."
            ),
            Self::WrongType => "A filter's value is not of its field's type: text for a data, \
                                select or link field, a whole number for an int, a decimal \
                                string of minor units for money (\"1050\"), YYYY-MM-DD for a \
                                date, true or false for a check, or null for no value."
                .to_owned(),
        }
    }
}

impl Filterable {
    /// The fields of `record_type` a filter may name: every field but table fields and
    /// sensitive ones.
    pub fn of(record_type: &RecordType) -> Self {
        let fields = record_type
            .fields()
            .filter(|field| !field.sensitive)
            .filter_map(|field| value_kind(&field.kind).map(|kind| (field.name.clone(), kind)))
            .collect();
        Self { fields }
    }

    /// `filters` checked against these fields.
    ///
    /// # Errors
    /// [`BadFilter`] for the first filter refused.
    pub fn check(&self, filters: &[FieldFilter]) -> Result<Vec<Filter>, BadFilter> {
        if filters.len() > MAX_FILTERS {
            return Err(BadFilter::TooMany);
        }
        filters.iter().map(|filter| self.check_one(filter)).collect()
    }

    fn check_one(&self, filter: &FieldFilter) -> Result<Filter, BadFilter> {
        let kind = *self.fields.get(&filter.field).ok_or(BadFilter::Field)?;
        let test = match filter.op {
            FilterOp::Eq => Test::Eq(scalar(&filter.value).ok_or(BadFilter::NotAScalar)?),
            FilterOp::Ne => Test::Ne(scalar(&filter.value).ok_or(BadFilter::NotAScalar)?),
            FilterOp::In => Test::In(list(&filter.value).ok_or(BadFilter::NotAList)?),
        };
        if !test.values().iter().all(|value| fits(kind, value)) {
            return Err(BadFilter::WrongType);
        }
        Ok(Filter { field: filter.field.clone(), test })
    }
}

/// The character Postgres refuses in a text value.
const NUL: char = '\0';

/// The type of a field kind's values; `None` for a table field, which can't be filtered on.
fn value_kind(kind: &FieldKind) -> Option<ValueKind> {
    match kind {
        FieldKind::Data { .. }
        | FieldKind::Text
        | FieldKind::Select { .. }
        | FieldKind::Link { .. } => Some(ValueKind::Text),
        FieldKind::Int => Some(ValueKind::Int),
        FieldKind::Currency { .. } => Some(ValueKind::Money),
        FieldKind::Check { .. } => Some(ValueKind::Bool),
        FieldKind::Date => Some(ValueKind::Date),
        FieldKind::Table { .. } => None,
    }
}

/// Whether `value` is one a field of `kind` can hold as it travels, or `null` for none.
fn fits(kind: ValueKind, value: &Value) -> bool {
    match (kind, value) {
        (ValueKind::Bool, Value::Bool(_)) => true,
        // Postgres takes no NUL in text: refused here, not by the database after the first read.
        (ValueKind::Text, Value::String(text)) => !text.contains(NUL),
        (ValueKind::Bool, _) => false,
        (_, Value::Null) => true,
        (ValueKind::Int, Value::Number(number)) => number.as_i64().is_some(),
        (ValueKind::Money, Value::String(text)) => money_units(text).is_some(),
        (ValueKind::Date, Value::String(text)) => is_iso_date(text),
        _ => false,
    }
}

/// The minor units `text` holds if it is written as a read writes money: an optional `-`, then
/// digits with no leading zero (`"0"` itself, never `"-0"`), within a `bigint`. One spelling per
/// amount, so comparing the stored integer and comparing the text a read gives agree.
pub(crate) fn money_units(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_digits = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    let has_leading_zero = digits.len() > 1 && digits.starts_with('0');
    if !is_digits || has_leading_zero || text == "-0" {
        return None;
    }
    text.parse().ok()
}

/// `value` if it is a scalar (not an array or an object).
fn scalar(value: &Value) -> Option<Value> {
    match value {
        Value::Array(_) | Value::Object(_) => None,
        other => Some(other.clone()),
    }
}

/// `value`'s items if it is an array of 1 to `MAX_FILTER_VALUES` scalars.
fn list(value: &Value) -> Option<Vec<Value>> {
    let Value::Array(values) = value else { return None };
    if values.is_empty() || values.len() > MAX_FILTER_VALUES {
        return None;
    }
    values.iter().map(scalar).collect()
}

impl Test {
    /// The values compared with.
    pub(crate) fn values(&self) -> &[Value] {
        match self {
            Self::Eq(value) | Self::Ne(value) => std::slice::from_ref(value),
            Self::In(values) => values,
        }
    }
}

impl Filter {
    /// The field the filter names.
    pub fn field(&self) -> &str {
        &self.field
    }

    /// Whether the condition holds for `value` (`null` for no value).
    pub fn holds(&self, value: &Value) -> bool {
        match &self.test {
            Test::Eq(wanted) => value == wanted,
            Test::Ne(unwanted) => value != unwanted,
            Test::In(wanted) => wanted.contains(value),
        }
    }

    /// Whether the condition holds for the record `values`, a missing field as `null`.
    pub fn holds_in(&self, values: &Record) -> bool {
        match values.get(&self.field) {
            Some(value) => self.holds(value),
            None => self.holds(&Value::Null),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::tests::sample_schema;

    fn order() -> Filterable {
        Filterable::of(sample_schema().get("order").unwrap())
    }

    fn refused(filters: &[FieldFilter]) -> BadFilter {
        order().check(filters).unwrap_err()
    }

    #[test]
    fn every_field_but_a_table_may_be_filtered_on() {
        let order = order();
        for field in ["code", "party", "currency", "total", "due", "kind", "notes", "seen"] {
            assert!(order.check(&[FieldFilter::eq(field, Value::Null)]).is_ok(), "{field}");
        }
        assert!(order.check(&[FieldFilter::eq("paid", false)]).is_ok());
        assert_eq!(refused(&[FieldFilter::eq("lines", "x")]), BadFilter::Field);
        assert_eq!(refused(&[FieldFilter::eq("nothing", "x")]), BadFilter::Field);
        assert!(order.check(&[]).unwrap().is_empty());
    }

    #[test]
    fn a_sensitive_field_can_not_be_filtered_on() {
        let secret = RecordType::standalone("vault", "Vault", erpcraft_meta::NamingRule::Custom)
            .section(None, vec![erpcraft_meta::Field::data("token", "Token").sensitive()]);
        let filterable = Filterable::of(&secret);
        let refused = filterable.check(&[FieldFilter::eq("token", "x")]).unwrap_err();
        assert_eq!(refused, BadFilter::Field);
    }

    #[test]
    fn values_of_the_fields_type_pass() {
        let filters = [
            FieldFilter::eq("code", "AB"),
            FieldFilter::ne("party", "Acme"),
            FieldFilter::eq("seen", 3),
            FieldFilter::one_of("total", vec![json!("1050"), json!("-7"), json!("0"), json!(null)]),
            FieldFilter::eq("due", "2026-12-18"),
            FieldFilter::eq("paid", true),
            FieldFilter::ne("kind", Value::Null),
        ];
        assert_eq!(order().check(&filters).unwrap().len(), filters.len());
    }

    #[test]
    fn values_of_another_type_are_refused() {
        for filter in [
            FieldFilter::eq("code", 12),
            FieldFilter::eq("party", 4),
            FieldFilter::eq("seen", "3"),
            FieldFilter::eq("seen", 3.5),
            FieldFilter::eq("total", 1050),
            FieldFilter::eq("total", "10.50"),
            FieldFilter::eq("total", "+5"),
            FieldFilter::eq("total", "007"),
            FieldFilter::eq("total", "-0"),
            FieldFilter::eq("total", "9223372036854775808"),
            FieldFilter::eq("due", "18.12.2026"),
            FieldFilter::eq("paid", Value::Null),
            FieldFilter::eq("paid", "true"),
            FieldFilter::one_of("seen", vec![json!(1), json!("2")]),
        ] {
            assert_eq!(refused(std::slice::from_ref(&filter)), BadFilter::WrongType, "{filter:?}");
        }
    }

    #[test]
    fn text_with_a_nul_is_refused_alone_and_in_a_list() {
        let alone = FieldFilter::eq("code", "A\0B");
        let listed = FieldFilter::one_of("party", vec![json!("ok"), json!("x\0")]);
        for filter in [alone, listed] {
            assert_eq!(refused(std::slice::from_ref(&filter)), BadFilter::WrongType, "{filter:?}");
        }
    }

    #[test]
    fn bad_shapes_and_too_many_filters_are_refused() {
        assert_eq!(refused(&[FieldFilter::eq("code", json!(["a"]))]), BadFilter::NotAScalar);
        assert_eq!(refused(&[FieldFilter::ne("code", json!({"a": 1}))]), BadFilter::NotAScalar);
        let not_a_list = FieldFilter { op: FilterOp::In, ..FieldFilter::eq("code", "a") };
        assert_eq!(refused(&[not_a_list]), BadFilter::NotAList);
        assert_eq!(refused(&[FieldFilter::one_of("code", Vec::new())]), BadFilter::NotAList);
        let long = vec![json!("a"); MAX_FILTER_VALUES + 1];
        assert_eq!(refused(&[FieldFilter::one_of("code", long)]), BadFilter::NotAList);
        let nested = vec![json!(["a"])];
        assert_eq!(refused(&[FieldFilter::one_of("code", nested)]), BadFilter::NotAList);
        let many = vec![FieldFilter::eq("code", "a"); MAX_FILTERS + 1];
        assert_eq!(refused(&many), BadFilter::TooMany);
    }

    #[test]
    fn money_has_one_spelling_per_amount() {
        assert_eq!(money_units("1050"), Some(1050));
        assert_eq!(money_units("-7"), Some(-7));
        assert_eq!(money_units("0"), Some(0));
        assert_eq!(money_units("-9223372036854775808"), Some(i64::MIN));
        for bad in ["", "-", "-0", "00", "01", "+1", "1.0", " 1", "9223372036854775808"] {
            assert_eq!(money_units(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_filter_holds_by_the_value_a_read_gives_a_missing_one_as_null() {
        let checked = order()
            .check(&[
                FieldFilter::eq("code", "AB"),
                FieldFilter::ne("notes", "x"),
                FieldFilter::one_of("kind", vec![json!("In"), Value::Null]),
            ])
            .unwrap();
        let Value::Object(record) = json!({"code": "AB", "notes": null}) else { panic!() };
        assert!(checked.iter().all(|filter| filter.holds_in(&record)));
        let Value::Object(other) = json!({"code": "AB", "notes": "x", "kind": "In"}) else {
            panic!()
        };
        let held: Vec<bool> = checked.iter().map(|filter| filter.holds_in(&other)).collect();
        assert_eq!(held, [true, false, true]);
        assert_eq!(checked.first().map(Filter::field), Some("code"));
    }
}
