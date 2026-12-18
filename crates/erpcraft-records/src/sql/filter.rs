// SPDX-License-Identifier: AGPL-3.0-only
//! A list's field filters (`crate::filter`, already checked) as conditions on the record's
//! table, all of which the query's `WHERE` adds to the permission's. The column comes from the
//! [`Shape`] (the record type's own definition), never from the request; every value is a
//! numbered parameter.
//!
//! Each condition means what [`crate::filter::Filter::holds_in`] means on the record as a read
//! gives it, a missing value being `null`:
//!
//! | Filter | Condition |
//! |---|---|
//! | `eq` a value | `col = $n` |
//! | `eq` `null` | `col IS NULL` |
//! | `ne` a value | `col IS DISTINCT FROM $n` (a record with no value is in) |
//! | `ne` `null` | `col IS NOT NULL` |
//! | `in` values | `col = ANY($n)`, with `OR col IS NULL` when `null` is among them |
//!
//! A text, int or check field compares its column; money compares the stored integer with the
//! amount its decimal string holds (one spelling per amount, so this is the text comparison);
//! a date compares with the value cast in the statement (`$n::date`, as dates are bound); a
//! link compares the linked record's name, read through the same subquery a read uses.

use serde_json::Value;

use super::bind::PgQuery;
use super::select::{RECORD, column_expr};
use crate::error::RecordError;
use crate::filter::{BadFilter, Filter, Test, money_units};
use crate::shape::{Column, ColumnKind, Shape};

/// One value bound for a condition, in its column's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilterParam {
    /// `text`: a text field's value, a date's text, a link's name.
    Text(String),
    /// `bigint`: an int, or money in minor units.
    Int(i64),
    /// `boolean`.
    Bool(bool),
    /// `text[]`.
    Texts(Vec<String>),
    /// `bigint[]`.
    Ints(Vec<i64>),
    /// `boolean[]`.
    Bools(Vec<bool>),
}

/// The conditions of a list's filters, and the values they bind in order.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FieldConditions {
    /// One condition per filter, in the filters' order.
    pub(crate) sql: Vec<String>,
    /// The values, numbered from the first parameter given.
    pub(crate) params: Vec<FilterParam>,
}

/// The conditions of `filters` on `shape`'s table, numbering parameters from `first_param`.
///
/// # Errors
/// [`RecordError::BadFilter`] for a filter on a field with no column or a value its column
/// can't hold, which checked filters never have.
pub(crate) fn field_conditions(
    shape: &Shape<'_>,
    filters: &[Filter],
    first_param: usize,
) -> Result<FieldConditions, RecordError> {
    let mut conditions = FieldConditions::default();
    let mut next = first_param;
    for filter in filters {
        let column = shape
            .columns
            .iter()
            .find(|column| column.field.name == filter.field)
            .ok_or(RecordError::BadFilter(BadFilter::Field))?;
        let (sql, param) = condition(column, &filter.test, next).map_err(RecordError::BadFilter)?;
        if let Some(param) = param {
            conditions.params.push(param);
            next = next.saturating_add(1);
        }
        conditions.sql.push(sql);
    }
    Ok(conditions)
}

/// `query` with `params` bound as its next parameters, in order.
pub(crate) fn bind_filters(query: PgQuery<'_>, params: Vec<FilterParam>) -> PgQuery<'_> {
    params.into_iter().fold(query, |query, param| match param {
        FilterParam::Text(text) => query.bind(text),
        FilterParam::Int(number) => query.bind(number),
        FilterParam::Bool(flag) => query.bind(flag),
        FilterParam::Texts(texts) => query.bind(texts),
        FilterParam::Ints(numbers) => query.bind(numbers),
        FilterParam::Bools(flags) => query.bind(flags),
    })
}

/// One filter's condition on `column`, with parameter `param` if it binds a value.
fn condition(
    column: &Column<'_>,
    test: &Test,
    param: usize,
) -> Result<(String, Option<FilterParam>), BadFilter> {
    let left = left_side(column);
    let kind = &column.kind;
    Ok(match test {
        Test::Eq(Value::Null) => (format!("{left} IS NULL"), None),
        Test::Ne(Value::Null) => (format!("{left} IS NOT NULL"), None),
        Test::Eq(value) => {
            let sql = format!("{left} = {}", placeholder(kind, param));
            (sql, Some(one(kind, value)?))
        }
        Test::Ne(value) => {
            let sql = format!("{left} IS DISTINCT FROM {}", placeholder(kind, param));
            (sql, Some(one(kind, value)?))
        }
        Test::In(values) => one_of(column, &left, (values, param))?,
    })
}

/// An `in` filter's condition: any of the values present, or no value when `null` is listed.
fn one_of(
    column: &Column<'_>,
    left: &str,
    (values, param): (&[Value], usize),
) -> Result<(String, Option<FilterParam>), BadFilter> {
    let present: Vec<&Value> = values.iter().filter(|value| !value.is_null()).collect();
    if present.is_empty() {
        return Ok((format!("{left} IS NULL"), None));
    }
    let any = format!("{left} = ANY({})", array_placeholder(&column.kind, param));
    let sql = if present.len() < values.len() { format!("({any} OR {left} IS NULL)") } else { any };
    Ok((sql, Some(many(&column.kind, &present)?)))
}

/// What a condition compares: the column, or for a link the linked record's name.
fn left_side(column: &Column<'_>) -> String {
    match column.kind {
        ColumnKind::Link(_) => column_expr(column, RECORD),
        _ => format!("{RECORD}.{}", column.ident.quoted()),
    }
}

/// Parameter `param` as the column's type takes it.
fn placeholder(kind: &ColumnKind, param: usize) -> String {
    match kind {
        ColumnKind::Date => format!("${param}::date"),
        _ => format!("${param}"),
    }
}

/// Parameter `param`, an array, as the column's type takes it.
fn array_placeholder(kind: &ColumnKind, param: usize) -> String {
    match kind {
        ColumnKind::Date => format!("${param}::date[]"),
        _ => format!("${param}"),
    }
}

/// `value` bound in its column's type.
fn one(kind: &ColumnKind, value: &Value) -> Result<FilterParam, BadFilter> {
    let param = match kind {
        ColumnKind::Text | ColumnKind::Date | ColumnKind::Link(_) => {
            value.as_str().map(|text| FilterParam::Text(text.to_owned()))
        }
        ColumnKind::Int => value.as_i64().map(FilterParam::Int),
        ColumnKind::Money => value.as_str().and_then(money_units).map(FilterParam::Int),
        ColumnKind::Bool => value.as_bool().map(FilterParam::Bool),
    };
    param.ok_or(BadFilter::WrongType)
}

/// `values` bound as one array in their column's type.
fn many(kind: &ColumnKind, values: &[&Value]) -> Result<FilterParam, BadFilter> {
    let values = values.iter().copied();
    let param = match kind {
        ColumnKind::Text | ColumnKind::Date | ColumnKind::Link(_) => values
            .map(|value| value.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .map(FilterParam::Texts),
        ColumnKind::Int => values.map(Value::as_i64).collect::<Option<_>>().map(FilterParam::Ints),
        ColumnKind::Money => values
            .map(|value| value.as_str().and_then(money_units))
            .collect::<Option<_>>()
            .map(FilterParam::Ints),
        ColumnKind::Bool => {
            values.map(Value::as_bool).collect::<Option<_>>().map(FilterParam::Bools)
        }
    };
    param.ok_or(BadFilter::WrongType)
}

#[cfg(test)]
mod tests {
    use erpcraft_api::FieldFilter;
    use serde_json::json;

    use super::*;
    use crate::filter::Filterable;
    use crate::shape::tests::sample_schema;

    fn conditions(filters: &[FieldFilter], first_param: usize) -> FieldConditions {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let checked = Filterable::of(shape.record_type).check(filters).unwrap();
        field_conditions(&shape, &checked, first_param).unwrap()
    }

    #[test]
    fn each_operator_has_its_condition_numbered_after_the_ones_before() {
        let found = conditions(
            &[
                FieldFilter::eq("code", "AB"),
                FieldFilter::ne("seen", 3),
                FieldFilter::eq("notes", Value::Null),
                FieldFilter::ne("kind", Value::Null),
                FieldFilter::one_of("paid", vec![json!(true)]),
            ],
            4,
        );
        assert_eq!(
            found.sql,
            [
                "r.\"code\" = $4",
                "r.\"seen\" IS DISTINCT FROM $5",
                "r.\"notes\" IS NULL",
                "r.\"kind\" IS NOT NULL",
                "r.\"paid\" = ANY($6)",
            ]
        );
        let params =
            [FilterParam::Text("AB".into()), FilterParam::Int(3), FilterParam::Bools(vec![true])];
        assert_eq!(found.params, params);
    }

    #[test]
    fn money_binds_its_minor_units_and_a_date_is_cast() {
        let found = conditions(
            &[
                FieldFilter::eq("total", "-1050"),
                FieldFilter::one_of("due", vec![json!("2026-12-18"), Value::Null]),
            ],
            1,
        );
        assert_eq!(
            found.sql,
            ["r.\"total\" = $1", "(r.\"due\" = ANY($2::date[]) OR r.\"due\" IS NULL)"]
        );
        let dates = FilterParam::Texts(vec!["2026-12-18".into()]);
        assert_eq!(found.params, [FilterParam::Int(-1050), dates]);
        let on_a_day = conditions(&[FieldFilter::ne("due", "2026-12-18")], 2);
        assert_eq!(on_a_day.sql, ["r.\"due\" IS DISTINCT FROM $2::date"]);
    }

    #[test]
    fn a_link_compares_the_linked_records_name() {
        let found = conditions(&[FieldFilter::eq("party", "Acme")], 2);
        assert_eq!(
            found.sql,
            ["(SELECT l.\"name\" FROM \"party\" AS l WHERE l.\"tenant_id\" = r.\"tenant_id\" \
              AND l.\"id\" = r.\"party\") = $2"]
        );
        assert_eq!(found.params, [FilterParam::Text("Acme".into())]);
    }

    #[test]
    fn an_in_listing_only_null_binds_nothing() {
        let found = conditions(&[FieldFilter::one_of("seen", vec![Value::Null])], 1);
        assert_eq!(found.sql, ["r.\"seen\" IS NULL"]);
        assert!(found.params.is_empty());
        assert_eq!(conditions(&[], 1), FieldConditions::default());
    }
}
