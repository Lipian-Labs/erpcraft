// SPDX-License-Identifier: AGPL-3.0-only
//! What a numbering series needs from a checked body, with no I/O: which of today's date and the
//! company's abbreviation its pattern uses (so the database is asked only for those), and the
//! text of every field its `{field}` tokens name, as `erpcraft_meta::naming::SeriesContext`
//! takes them: a data or select value as it stands, an int in decimal, a date as `YYYY-MM-DD`.
//! A token whose field the body leaves empty is refused, naming the field.

use erpcraft_api::ErrorDetail;
use erpcraft_meta::FieldKind;
use erpcraft_meta::naming::{Part, SeriesPattern};

use super::check::{CheckedBody, detail};
use super::value::Checked;
use crate::shape::Shape;

/// The issue of a field a series token needs and the body leaves empty.
pub(crate) const NEEDED_BY_SERIES: &str = "is required: the record's name is made from it";

/// The issue of a field a series token names whose value cannot go into a name (the schema
/// refuses such a pattern, so only a pattern built past it meets this).
const NOT_IN_NAME: &str = "cannot go into the record's name";

/// The values of a series pattern's tokens that the database gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SeriesNeeds {
    /// A date token: today in the tenant's time zone.
    pub(crate) date: bool,
    /// `ABBR`: the abbreviation of the record's company.
    pub(crate) company_abbr: bool,
}

/// What `pattern`'s tokens need from the database.
pub(crate) fn series_needs(pattern: &SeriesPattern) -> SeriesNeeds {
    parts(pattern).fold(SeriesNeeds::default(), |needs, part| match part {
        Part::Date(_) => SeriesNeeds { date: true, ..needs },
        Part::CompanyAbbr => SeriesNeeds { company_abbr: true, ..needs },
        Part::Literal(_) | Part::Field(_) => needs,
    })
}

/// The `(field, text)` of every field `pattern`'s `{field}` tokens name, each once, from
/// `checked`, a body of `shape`.
///
/// # Errors
/// One detail per field that is empty or cannot go into a name.
pub(crate) fn series_fields(
    shape: &Shape<'_>,
    checked: &CheckedBody,
    pattern: &SeriesPattern,
) -> Result<Vec<(String, String)>, Vec<ErrorDetail>> {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut details: Vec<ErrorDetail> = Vec::new();
    for part in parts(pattern) {
        let Part::Field(field) = part else { continue };
        let seen = fields.iter().any(|(name, _)| name == field)
            || details.iter().any(|refused| refused.field == *field);
        if seen {
            continue;
        }
        match field_text(shape, checked, field) {
            Ok(text) => fields.push((field.clone(), text)),
            Err(issue) => details.push(detail(field, issue)),
        }
    }
    if details.is_empty() { Ok(fields) } else { Err(details) }
}

/// Every part of `pattern` but the number, before it and after it.
fn parts(pattern: &SeriesPattern) -> impl Iterator<Item = &Part> {
    pattern.prefix_parts().iter().chain(pattern.suffix_parts())
}

/// Field `field`'s value in `checked` as a name takes it, or the issue with it.
fn field_text(
    shape: &Shape<'_>,
    checked: &CheckedBody,
    field: &str,
) -> Result<String, &'static str> {
    let (index, column) = shape
        .columns
        .iter()
        .enumerate()
        .find(|(_, column)| column.field.name == field)
        .ok_or(NOT_IN_NAME)?;
    let usable = matches!(
        column.field.kind,
        FieldKind::Data { .. } | FieldKind::Select { .. } | FieldKind::Int | FieldKind::Date
    );
    if !usable {
        return Err(NOT_IN_NAME);
    }
    match checked.columns.get(index) {
        Some(Checked::Text(Some(text)) | Checked::Date(Some(text))) => Ok(text.clone()),
        Some(Checked::Int(Some(number))) => Ok(number.to_string()),
        Some(Checked::Text(None) | Checked::Date(None) | Checked::Int(None)) => {
            Err(NEEDED_BY_SERIES)
        }
        Some(
            Checked::Money(_) | Checked::Bool(_) | Checked::Link(_) | Checked::LinkById { .. },
        )
        | None => Err(NOT_IN_NAME),
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::Record;
    use serde_json::{Value, json};

    use super::*;
    use crate::body::check::check_body;
    use crate::shape::tests::series_schema;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    fn voucher_pattern() -> SeriesPattern {
        SeriesPattern::parse("ABBR.-.{code}.-.{line}.-.{due}.-.####").unwrap()
    }

    #[test]
    fn asks_the_database_only_for_the_tokens_the_pattern_has() {
        let abbr_only = SeriesNeeds { date: false, company_abbr: true };
        assert_eq!(series_needs(&voucher_pattern()), abbr_only);
        let dated = SeriesPattern::parse("A-.YYYY.-.####.-.MM").unwrap();
        assert_eq!(series_needs(&dated), SeriesNeeds { date: true, company_abbr: false });
        let plain = SeriesPattern::parse("A-.{code}.####").unwrap();
        assert_eq!(series_needs(&plain), SeriesNeeds::default());
    }

    #[test]
    fn writes_data_as_it_stands_an_int_in_decimal_and_a_date_in_iso_form() {
        let schema = series_schema();
        let shape = Shape::of(&schema, "voucher").unwrap();
        let body = record(json!({"code": "AB-1", "line": -42, "due": "2026-02-28"}));
        let checked = check_body(&shape, &body).unwrap();
        let fields = series_fields(&shape, &checked, &voucher_pattern()).unwrap();
        let expected = [("code", "AB-1"), ("line", "-42"), ("due", "2026-02-28")]
            .map(|(field, text)| (field.to_owned(), text.to_owned()));
        assert_eq!(fields, expected);
    }

    #[test]
    fn a_field_named_twice_is_given_once() {
        let schema = series_schema();
        let shape = Shape::of(&schema, "voucher").unwrap();
        let checked = check_body(&shape, &record(json!({"line": 7}))).unwrap();
        let twice = SeriesPattern::parse("{line}.-.###.-.{line}").unwrap();
        let fields = series_fields(&shape, &checked, &twice).unwrap();
        assert_eq!(fields, [("line".to_owned(), "7".to_owned())]);
    }

    #[test]
    fn an_empty_field_is_refused_naming_it_and_a_text_cannot_go_into_a_name() {
        let schema = series_schema();
        let shape = Shape::of(&schema, "voucher").unwrap();
        let checked = check_body(&shape, &record(json!({"line": 7, "notes": "x"}))).unwrap();
        let details = series_fields(&shape, &checked, &voucher_pattern()).unwrap_err();
        let fields: Vec<(&str, &str)> =
            details.iter().map(|detail| (detail.field.as_str(), detail.issue.as_str())).collect();
        assert_eq!(fields, [("code", NEEDED_BY_SERIES), ("due", NEEDED_BY_SERIES)]);
        // A pattern the schema would refuse, built past it: a text and an unknown field.
        let unusable = SeriesPattern::parse("{notes}.-.{nothing}.-.###").unwrap();
        let details = series_fields(&shape, &checked, &unusable).unwrap_err();
        let fields: Vec<(&str, &str)> =
            details.iter().map(|detail| (detail.field.as_str(), detail.issue.as_str())).collect();
        assert_eq!(fields, [("notes", NOT_IN_NAME), ("nothing", NOT_IN_NAME)]);
    }
}
