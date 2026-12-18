// SPDX-License-Identifier: AGPL-3.0-only
//! Constants written into existing rows by a fill: [`Literal`], checked against the field it fills
//! and quoted as SQL.

use crate::definition::{Field, FieldKind};
use crate::error::MetaError;
use crate::ident::sql_literal;

/// A constant written into existing rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Literal {
    /// Text, for a data, text, select or date field (a date as `YYYY-MM-DD`).
    Text(String),
    /// A whole number, for an int, currency or link field (a link holds the target's id).
    Int(i64),
    /// Yes or no, for a check field.
    Bool(bool),
}

/// The literal as SQL; text has been checked by [`check_literal`] first.
pub(crate) fn literal_sql(literal: &Literal) -> String {
    match literal {
        Literal::Text(text) => sql_literal(text),
        Literal::Int(number) => number.to_string(),
        Literal::Bool(flag) => flag.to_string(),
    }
}

/// Refuses a literal of the wrong type for the field, text with control characters, text longer
/// than a data field, and a select value that is not one of its options.
pub(crate) fn check_literal(
    record_type: &str,
    field: &Field,
    literal: &Literal,
) -> Result<(), MetaError> {
    let invalid = |reason| MetaError::InvalidFill {
        record_type: record_type.to_owned(),
        field: field.name.clone(),
        reason,
    };
    match (literal, &field.kind) {
        (Literal::Text(text), _) if text.chars().any(char::is_control) => {
            Err(invalid("holds control characters"))
        }
        (Literal::Text(text), FieldKind::Data { max_length })
            if text.chars().count() > usize::from(*max_length) =>
        {
            Err(invalid("is longer than the field"))
        }
        (Literal::Text(text), FieldKind::Select { options })
            if !options.iter().any(|option| option == text) =>
        {
            Err(invalid("is not one of the field's options"))
        }
        (
            Literal::Text(_),
            FieldKind::Data { .. } | FieldKind::Text | FieldKind::Select { .. } | FieldKind::Date,
        )
        | (Literal::Int(_), FieldKind::Int | FieldKind::Currency { .. } | FieldKind::Link { .. })
        | (Literal::Bool(_), FieldKind::Check { .. }) => Ok(()),
        _ => Err(invalid("is not of the field's type")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_become_sql() {
        assert_eq!(literal_sql(&Literal::Text("O'Brien".into())), "'O''Brien'");
        assert_eq!(literal_sql(&Literal::Int(-3)), "-3");
        assert_eq!(literal_sql(&Literal::Bool(true)), "true");
    }

    #[test]
    fn a_select_value_must_be_one_of_the_options() {
        let field = Field::select("kind", "Kind", &["A", "B"]);
        let error = check_literal("item", &field, &Literal::Text("C".into())).unwrap_err();
        assert!(matches!(error, MetaError::InvalidFill { .. }), "{error:?}");
    }
}
