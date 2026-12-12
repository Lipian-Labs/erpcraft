// SPDX-License-Identifier: AGPL-3.0-only
//! The check [`crate::Schema::new`] runs on a record type named by a numbering series.

use super::error::PatternError;
use super::pattern::{DATE_TEXT_LENGTH, INT_TEXT_LENGTH, Part, SeriesPattern};

/// The company abbreviation's token, as a pattern writes it.
const ABBR_TOKEN: &str = "ABBR";
use crate::definition::{FieldKind, RecordType};

/// The series pattern parses, every field token names a field of `record_type` whose value can
/// go into a name (not a personal or sensitive one: a name is shown and audited in full), and no
/// name it writes can pass the name column; and a growing number cannot make two names one.
///
/// The number is written with at least its `#` digits and more once it outgrows them, so where a
/// value of variable width is on one side of it, digits must not run from that side into the
/// number: `{kind}.1.#` writes `A111` for `A1` at 1 and for `A` at 11. So a side with a value of
/// variable width must put a character that is not a digit against the number. A side whose
/// parts all have a fixed width needs nothing: its names differ in length exactly as their
/// numbers do. (A field's value that itself holds the text between two tokens can still make two
/// names one; the record table's unique name refuses the second.)
pub(crate) fn check_series(record_type: &RecordType, pattern: &str) -> Result<(), PatternError> {
    let pattern = SeriesPattern::parse(pattern)?;
    pattern.check_name_length(|field| series_field_length(record_type, field))?;
    let before = pattern.prefix_parts();
    let after = pattern.suffix_parts();
    let ends_apart = matches!(before.last(), Some(Part::Literal(text)) if !ends_in_digit(text));
    let starts_apart =
        matches!(after.first(), Some(Part::Literal(text)) if !starts_with_digit(text));
    let sides = [(before, ends_apart), (after, starts_apart)];
    for (parts, apart) in sides {
        let variable = parts.iter().find_map(|part| variable_token(record_type, part));
        if let (Some(token), false) = (variable, apart) {
            return Err(PatternError::VariableNextToCounter { token });
        }
    }
    Ok(())
}

fn ends_in_digit(text: &str) -> bool {
    text.chars().next_back().is_some_and(|last| last.is_ascii_digit())
}

fn starts_with_digit(text: &str) -> bool {
    text.chars().next().is_some_and(|first| first.is_ascii_digit())
}

/// `part` as the pattern writes it, if its value has no fixed width: the company abbreviation,
/// or a field other than a date or a select whose options all have one length. Text and date
/// tokens always write the same number of characters.
fn variable_token(record_type: &RecordType, part: &Part) -> Option<String> {
    match part {
        Part::Field(field) if has_fixed_width(record_type, field) => None,
        Part::Field(field) => Some(format!("{{{field}}}")),
        Part::CompanyAbbr => Some(ABBR_TOKEN.to_owned()),
        Part::Literal(_) | Part::Date(_) => None,
    }
}

/// `true` if field `name`'s value always has the same number of characters in a name: a date,
/// or a select whose options all do.
fn has_fixed_width(record_type: &RecordType, name: &str) -> bool {
    match record_type.field(name).map(|field| &field.kind) {
        Some(FieldKind::Date) => true,
        Some(FieldKind::Select { options }) => {
            let mut lengths = options.iter().map(|option| option.chars().count());
            lengths.next().is_some_and(|first| lengths.all(|length| length == first))
        }
        _ => false,
    }
}

/// The most characters field `name`'s value has in a name: a data field's maximum length, a
/// select field's longest option, an int or a date as text. A link (its target's name, up to the
/// whole name column), a text, a money amount, a check and a table cannot go into a name.
fn series_field_length(record_type: &RecordType, name: &str) -> Result<usize, PatternError> {
    let field = record_type
        .field(name)
        .ok_or_else(|| PatternError::UnknownField { field: name.to_owned() })?;
    if field.personal || field.sensitive {
        return Err(PatternError::PrivateField { field: name.to_owned() });
    }
    match &field.kind {
        FieldKind::Data { max_length } => Ok(usize::from(*max_length)),
        FieldKind::Select { options } => {
            Ok(options.iter().map(|option| option.chars().count()).max().unwrap_or(0))
        }
        FieldKind::Int => Ok(INT_TEXT_LENGTH),
        FieldKind::Date => Ok(DATE_TEXT_LENGTH),
        FieldKind::Link { .. }
        | FieldKind::Text
        | FieldKind::Currency { .. }
        | FieldKind::Check { .. }
        | FieldKind::Table { .. } => Err(PatternError::UnusableField { field: name.to_owned() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::definition::{Field, NamingRule};
    use crate::naming::MAX_NAME_LENGTH;

    fn thing(fields: Vec<Field>) -> RecordType {
        RecordType::standalone("thing", "Thing", NamingRule::Custom).section(None, fields)
    }

    #[test]
    fn takes_each_usable_field_at_its_longest() {
        let record_type = thing(vec![
            Field::new("branch", "Branch", FieldKind::Data { max_length: 20 }),
            Field::select("kind", "Kind", &["IN", "RETURN"]),
            Field::int("line", "Line"),
            Field::date("posted", "Posted"),
        ]);
        for (field, length) in
            [("branch", 20), ("kind", 6), ("line", INT_TEXT_LENGTH), ("posted", DATE_TEXT_LENGTH)]
        {
            assert_eq!(series_field_length(&record_type, field), Ok(length), "{field}");
        }
        // 20 + 1 + 6 + 1 + 20 + 1 + 10 + 1 + 4 = 64.
        check_series(&record_type, "{branch}.-.{kind}.-.{line}.-.{posted}.-.####").unwrap();
    }

    #[test]
    fn refuses_fields_that_cannot_go_into_a_name() {
        let record_type = thing(vec![
            Field::link("currency", "Currency", "currency"),
            Field::text("notes", "Notes"),
            Field::check("done", "Done", false),
            Field::currency("amount", "Amount", "currency"),
            Field::table("rows", "Rows", "thing_row"),
        ]);
        for field in ["currency", "notes", "done", "amount", "rows"] {
            assert_eq!(
                check_series(&record_type, &format!("{{{field}}}.###")),
                Err(PatternError::UnusableField { field: field.to_owned() })
            );
        }
        assert_eq!(
            check_series(&record_type, "{missing}.###"),
            Err(PatternError::UnknownField { field: "missing".to_owned() })
        );
    }

    #[test]
    fn refuses_a_personal_or_sensitive_field() {
        let record_type = thing(vec![
            Field::new("phone", "Phone", FieldKind::Data { max_length: 20 }).personal(),
            Field::new("pin", "PIN", FieldKind::Data { max_length: 4 }).sensitive(),
        ]);
        for field in ["phone", "pin"] {
            assert_eq!(
                check_series(&record_type, &format!("{{{field}}}.###")),
                Err(PatternError::PrivateField { field: field.to_owned() })
            );
        }
    }

    #[test]
    fn refuses_a_variable_value_next_to_the_number() {
        let record_type = thing(vec![Field::select("kind", "Kind", &["IN", "RETURN"])]);
        for (pattern, token) in [
            ("{kind}.###", "{kind}"),
            ("T-.###.{kind}", "{kind}"),
            ("ABBR.###", "ABBR"),
            ("T-.###.ABBR", "ABBR"),
            // Digits between them do not keep them apart: `A1` at 1 and `A` at 11 both write
            // `A111` with `{kind}.1.#`.
            ("{kind}.1.###", "{kind}"),
            ("{kind}.YYYY.###", "{kind}"),
            ("{kind}.-1.###", "{kind}"),
            ("T-.###.1-.{kind}", "{kind}"),
            ("T-.###.YY.-.ABBR", "ABBR"),
        ] {
            assert_eq!(
                check_series(&record_type, pattern),
                Err(PatternError::VariableNextToCounter { token: token.to_owned() }),
                "{pattern}"
            );
        }
        // A character that is not a digit against the number is enough.
        for pattern in ["{kind}.-.###", "{kind}.YYYY.-.###", "{kind}.1-.###", "T-.###.-.ABBR"] {
            check_series(&record_type, pattern).unwrap();
        }
    }

    #[test]
    fn takes_fixed_width_values_next_to_the_number() {
        let record_type = thing(vec![
            Field::select("size", "Size", &["AA", "BB"]),
            Field::date("posted", "Posted"),
        ]);
        // Every name of a side has one length, so names differ as their numbers do.
        for pattern in ["{size}.###", "{size}.YY.###", "T-.###.{size}", "{posted}.###", "2026.###"]
        {
            check_series(&record_type, pattern).unwrap();
        }
    }

    #[test]
    fn refuses_a_field_too_long_for_the_name() {
        // A data field of the default length fills the whole name column by itself.
        let record_type = thing(vec![Field::data("title", "Title")]);
        assert_eq!(
            check_series(&record_type, "{title}.###"),
            Err(PatternError::NameTooLong { length: 143, limit: MAX_NAME_LENGTH })
        );
    }
}
