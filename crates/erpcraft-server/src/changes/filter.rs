// SPDX-License-Identifier: AGPL-3.0-only
//! A list subscription's filters (#49): checked when it starts ([`check_filters`]), then matched
//! against each row a subscription is sent ([`verdict`]).
//!
//! - **Checked once.** At most `erpcraft_api::MAX_FILTERS`; each names a field of the record type
//!   that is neither a table field nor a sensitive one, and compares with a JSON scalar (`eq`,
//!   `ne`) or a list of 1 to `erpcraft_api::MAX_FILTER_VALUES` scalars (`in`). Anything else is
//!   refused before the database is asked anything.
//! - **Matched against the record as it is now,** as the user may read it (the record store's
//!   read, which also decides the permission), when the event is sent, not as it was at the
//!   row's position, as the permission is decided now too. A record that matches is sent as
//!   any event. One that does not is sent with `left` only when the row changed a filtered field
//!   (so a screen drops it if it shows it); otherwise nothing is sent. Every change that moves a
//!   record into or out of the list changes a filtered field, and the event of the last such
//!   row is decided after it committed, so the last event a screen gets for a record says where
//!   it stands now.
//! - **A delete** is matched against what its audit row kept of the record: each open field's
//!   last value. A personal field's value is never kept, so a filter on one counts as holding;
//!   a delete is sent unless a kept value shows the record was outside the list.

use std::collections::BTreeSet;

use erpcraft_api::{FieldFilter, FilterOp, MAX_FILTER_VALUES, MAX_FILTERS, Record};
use erpcraft_core::audit::{Changes, FieldChange};
use serde_json::Value;

use super::access::Sight;
use super::row::FeedRow;

/// One checked condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Filter {
    field: String,
    test: Test,
}

/// How a [`Filter`] compares.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    Eq(Value),
    Ne(Value),
    In(Vec<Value>),
}

/// Why a subscription's filters were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadFilter {
    /// More than `MAX_FILTERS`.
    TooMany,
    /// A field the record type lacks, a table field or a sensitive one.
    Field,
    /// An `eq` or `ne` whose value is an array or an object.
    NotAScalar,
    /// An `in` whose value is not an array of 1 to `MAX_FILTER_VALUES` scalars.
    NotAList,
}

impl BadFilter {
    /// What the client is told.
    pub(crate) fn message(self) -> String {
        match self {
            Self::TooMany => format!("A list subscription takes at most {MAX_FILTERS} filters."),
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
        }
    }
}

/// `filters` checked against the fields that may be filtered on.
///
/// # Errors
/// [`BadFilter`] for the first filter refused.
pub(crate) fn check_filters(
    filters: &[FieldFilter],
    filterable: &BTreeSet<String>,
) -> Result<Vec<Filter>, BadFilter> {
    if filters.len() > MAX_FILTERS {
        return Err(BadFilter::TooMany);
    }
    filters.iter().map(|filter| check_one(filter, filterable)).collect()
}

fn check_one(filter: &FieldFilter, filterable: &BTreeSet<String>) -> Result<Filter, BadFilter> {
    if !filterable.contains(&filter.field) {
        return Err(BadFilter::Field);
    }
    let test = match filter.op {
        FilterOp::Eq => Test::Eq(scalar(&filter.value).ok_or(BadFilter::NotAScalar)?),
        FilterOp::Ne => Test::Ne(scalar(&filter.value).ok_or(BadFilter::NotAScalar)?),
        FilterOp::In => Test::In(list(&filter.value).ok_or(BadFilter::NotAList)?),
    };
    Ok(Filter { field: filter.field.clone(), test })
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

impl Filter {
    /// Whether the condition holds for `value` (`null` for no value).
    fn holds(&self, value: &Value) -> bool {
        match &self.test {
            Test::Eq(wanted) => value == wanted,
            Test::Ne(unwanted) => value != unwanted,
            Test::In(wanted) => wanted.contains(value),
        }
    }

    /// Whether the condition holds for the record `values`, a missing field as `null`.
    fn holds_in(&self, values: &Record) -> bool {
        match values.get(&self.field) {
            Some(value) => self.holds(value),
            None => self.holds(&Value::Null),
        }
    }
}

/// What a delete's audit row kept of the record: each open field's last value, and the names of
/// the personal fields, whose values it never holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Remains {
    values: Record,
    withheld: BTreeSet<String>,
}

impl Remains {
    /// What `changes`, a delete's, kept.
    pub(crate) fn of(changes: &Changes) -> Self {
        let mut remains = Self::default();
        for change in &changes.fields {
            match change {
                FieldChange::Value { field, old, .. } => {
                    remains.values.insert(field.clone(), old.clone());
                }
                FieldChange::Personal { field } => {
                    remains.withheld.insert(field.clone());
                }
            }
        }
        remains
    }

    /// Whether the record may have matched `filters`: `false` only when a kept value fails one.
    fn may_match(&self, filters: &[Filter]) -> bool {
        filters
            .iter()
            .all(|filter| self.withheld.contains(&filter.field) || filter.holds_in(&self.values))
    }
}

/// Whether `row` is sent to a subscription with `filters`, given what its user may learn of it
/// (`sight`): `None` for nothing, `Some(left)` for an event with that `left`.
pub(crate) fn verdict(filters: &[Filter], row: &FeedRow, sight: &Sight) -> Option<bool> {
    match sight {
        Sight::Hidden => None,
        _ if filters.is_empty() => Some(false),
        Sight::Readable(Some(values)) => {
            if filters.iter().all(|filter| filter.holds_in(values)) {
                Some(false)
            } else {
                touches(filters, &row.fields).then_some(true)
            }
        }
        Sight::Deleted(Some(remains)) => remains.may_match(filters).then_some(false),
        // Not read (never for a filtered subscription, which asks for the values): sent, since
        // the user may read it.
        Sight::Readable(None) | Sight::Deleted(None) => Some(false),
    }
}

/// Whether the row changed a field one of `filters` names.
fn touches(filters: &[Filter], fields: &[String]) -> bool {
    filters.iter().any(|filter| fields.contains(&filter.field))
}

#[cfg(test)]
mod tests {
    use erpcraft_api::Operation;
    use serde_json::json;

    use super::*;
    use crate::changes::cursor::Position;

    fn filterable() -> BTreeSet<String> {
        ["abbr", "tax_id", "country"].into_iter().map(str::to_owned).collect()
    }

    fn checked(filters: &[FieldFilter]) -> Vec<Filter> {
        check_filters(filters, &filterable()).unwrap()
    }

    fn row(operation: Operation, fields: &[&str]) -> FeedRow {
        FeedRow {
            position: Position { txid: 5, id: 1 },
            tenant_id: 1,
            record_type: "company".to_owned(),
            record_id: 3,
            operation,
            fields: fields.iter().map(|field| (*field).to_owned()).collect(),
            at: "2026-12-11T10:00:00Z".to_owned(),
        }
    }

    fn record(value: Value) -> Record {
        let Value::Object(record) = value else { panic!("an object") };
        record
    }

    fn readable(value: Value) -> Sight {
        Sight::Readable(Some(record(value)))
    }

    #[test]
    fn filters_on_known_open_fields_with_scalar_values_pass() {
        let filters = [
            FieldFilter::eq("tax_id", "OPEN"),
            FieldFilter::ne("abbr", Value::Null),
            FieldFilter::one_of("country", vec![json!("Spain"), json!("Peru")]),
        ];
        assert_eq!(checked(&filters).len(), 3);
        assert!(check_filters(&[], &filterable()).unwrap().is_empty());
    }

    #[test]
    fn unknown_fields_bad_values_and_too_many_filters_are_refused() {
        let refused = |filters: &[FieldFilter]| check_filters(filters, &filterable()).unwrap_err();
        assert_eq!(refused(&[FieldFilter::eq("roles", "x")]), BadFilter::Field);
        assert_eq!(refused(&[FieldFilter::eq("tax_id", json!(["a"]))]), BadFilter::NotAScalar);
        assert_eq!(refused(&[FieldFilter::ne("tax_id", json!({"a": 1}))]), BadFilter::NotAScalar);
        let not_a_list = FieldFilter { op: FilterOp::In, ..FieldFilter::eq("tax_id", "a") };
        assert_eq!(refused(&[not_a_list]), BadFilter::NotAList);
        assert_eq!(refused(&[FieldFilter::one_of("tax_id", Vec::new())]), BadFilter::NotAList);
        let long = vec![json!("a"); MAX_FILTER_VALUES + 1];
        assert_eq!(refused(&[FieldFilter::one_of("tax_id", long)]), BadFilter::NotAList);
        let nested = vec![json!(["a"])];
        assert_eq!(refused(&[FieldFilter::one_of("tax_id", nested)]), BadFilter::NotAList);
        let many = vec![FieldFilter::eq("tax_id", "a"); MAX_FILTERS + 1];
        assert_eq!(refused(&many), BadFilter::TooMany);
    }

    #[test]
    fn a_matching_record_is_sent_as_is_and_one_that_left_only_when_a_filtered_field_changed() {
        let filters = checked(&[FieldFilter::eq("tax_id", "OPEN")]);
        let open = readable(json!({"tax_id": "OPEN", "abbr": "TC"}));
        let closed = readable(json!({"tax_id": "CLOSED", "abbr": "TC"}));
        assert_eq!(verdict(&filters, &row(Operation::Change, &["abbr"]), &open), Some(false));
        assert_eq!(verdict(&filters, &row(Operation::Change, &["tax_id"]), &closed), Some(true));
        assert_eq!(verdict(&filters, &row(Operation::Change, &["abbr"]), &closed), None);
        assert_eq!(verdict(&filters, &row(Operation::Create, &[]), &closed), None);
        assert_eq!(verdict(&filters, &row(Operation::Create, &[]), &open), Some(false));
    }

    #[test]
    fn a_missing_value_is_null_and_every_filter_must_hold() {
        let filters = checked(&[
            FieldFilter::eq("tax_id", Value::Null),
            FieldFilter::one_of("abbr", vec![json!("TC"), json!("OC")]),
        ]);
        let change = row(Operation::Change, &["abbr"]);
        assert_eq!(verdict(&filters, &change, &readable(json!({"abbr": "OC"}))), Some(false));
        assert_eq!(verdict(&filters, &change, &readable(json!({"abbr": "XX"}))), Some(true));
        let with_tax = readable(json!({"abbr": "TC", "tax_id": "T"}));
        assert_eq!(verdict(&filters, &change, &with_tax), Some(true));
    }

    #[test]
    fn nothing_hidden_is_sent_and_without_filters_everything_readable_is() {
        let change = row(Operation::Change, &["abbr"]);
        assert_eq!(verdict(&[], &change, &Sight::Hidden), None);
        assert_eq!(verdict(&[], &change, &Sight::Readable(None)), Some(false));
        let filters = checked(&[FieldFilter::eq("tax_id", "OPEN")]);
        assert_eq!(verdict(&filters, &change, &Sight::Hidden), None);
    }

    #[test]
    fn a_delete_is_sent_unless_a_kept_value_shows_the_record_was_outside_the_list() {
        let changes: Changes = serde_json::from_value(json!({"fields": [
            {"kind": "value", "field": "tax_id", "old": "OPEN", "new": null},
            {"kind": "personal", "field": "abbr"},
        ]}))
        .unwrap();
        let deleted = Sight::Deleted(Some(Remains::of(&changes)));
        let delete = row(Operation::Delete, &[]);
        let open = checked(&[FieldFilter::eq("tax_id", "OPEN")]);
        assert_eq!(verdict(&open, &delete, &deleted), Some(false));
        let closed = checked(&[FieldFilter::eq("tax_id", "CLOSED")]);
        assert_eq!(verdict(&closed, &delete, &deleted), None);
        let withheld = checked(&[FieldFilter::eq("abbr", "ZZ")]);
        assert_eq!(verdict(&withheld, &delete, &deleted), Some(false), "a personal field");
        let unset = checked(&[FieldFilter::eq("country", Value::Null)]);
        assert_eq!(verdict(&unset, &delete, &deleted), Some(false), "no value kept is null");
    }
}
