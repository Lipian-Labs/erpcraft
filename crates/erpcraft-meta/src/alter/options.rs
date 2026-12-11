// SPDX-License-Identifier: AGPL-3.0-only
//! What the caller tells [`crate::alter_tables`]: values for columns that become `NOT NULL` on
//! tables that may hold rows, and the changes that lose data it may make.
//!
//! Every option names one field (or record type) and must be used by the migration it is given
//! for: an option nothing needs is refused, so a typo cannot pass unnoticed.

use std::fmt;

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

/// How existing rows get a value when a column becomes `NOT NULL`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillValue {
    /// A new column is added `NOT NULL DEFAULT value`, which fills existing rows without
    /// rewriting the table, and the default is dropped again (the definition has none). For an
    /// existing column that becomes required, its empty rows are set to the value.
    Default(Literal),
    /// A new column is added empty, every existing row is updated to the value, and only then is
    /// the column set `NOT NULL`. For an existing column that becomes required, its empty rows
    /// are set to the value.
    Backfill(Literal),
}

/// A value for one field that becomes `NOT NULL` on a table that already exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The record type that holds the field: for a child table, the child record type, so the
    /// value applies to every table built from it.
    pub record_type: String,
    /// The field.
    pub field: String,
    /// The value and how it is written.
    pub value: FillValue,
}

/// A change that loses stored data, refused unless [`AlterOptions::allow`] names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataLoss {
    /// Drop a standalone record type's table and every child table it has.
    DropRecordType {
        /// The record type.
        record_type: String,
    },
    /// Drop a field's column, or for a table field its child table.
    DropField {
        /// The record type that held the field (for a child table's column, the child record
        /// type).
        record_type: String,
        /// The field.
        field: String,
    },
    /// Shorten a data field: longer values are cut to the new length.
    NarrowField {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
    },
    /// Change a field's type (or a link's target, or a money field's currency field): the old
    /// column is dropped with its values and a new one added.
    ChangeFieldType {
        /// The record type.
        record_type: String,
        /// The field.
        field: String,
    },
}

impl fmt::Display for DataLoss {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DropRecordType { record_type } => {
                write!(f, "dropping record type `{record_type}`")
            }
            Self::DropField { record_type, field } => {
                write!(f, "dropping field `{record_type}.{field}`")
            }
            Self::NarrowField { record_type, field } => {
                write!(f, "narrowing field `{record_type}.{field}`")
            }
            Self::ChangeFieldType { record_type, field } => {
                write!(f, "changing the type of field `{record_type}.{field}`")
            }
        }
    }
}

/// What [`crate::alter_tables`] may do beyond the changes that keep every stored value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlterOptions {
    /// Values for fields that become `NOT NULL` on tables that already exist.
    pub fills: Vec<Fill>,
    /// The changes that lose data the migration may make.
    pub allow: Vec<DataLoss>,
}

impl AlterOptions {
    /// No fills and no lossy changes.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a value for `record_type.field`.
    #[must_use]
    pub fn fill(mut self, record_type: &str, field: &str, value: FillValue) -> Self {
        self.fills.push(Fill {
            record_type: record_type.to_owned(),
            field: field.to_owned(),
            value,
        });
        self
    }

    /// Allows one change that loses data.
    #[must_use]
    pub fn allow(mut self, loss: DataLoss) -> Self {
        self.allow.push(loss);
        self
    }
}

/// The options, with a note of which ones the migration used.
pub(crate) struct OptionUse<'o> {
    options: &'o AlterOptions,
    fills_used: Vec<bool>,
    allow_used: Vec<bool>,
}

impl<'o> OptionUse<'o> {
    pub(crate) fn new(options: &'o AlterOptions) -> Self {
        Self {
            options,
            fills_used: vec![false; options.fills.len()],
            allow_used: vec![false; options.allow.len()],
        }
    }

    /// The value for `record_type.field`, checked against the field's type.
    ///
    /// # Errors
    /// [`MetaError::MissingFill`] if none was given, [`MetaError::InvalidFill`] if it does not fit.
    pub(crate) fn fill(
        &mut self,
        record_type: &str,
        field: &Field,
    ) -> Result<FillValue, MetaError> {
        let found = self
            .options
            .fills
            .iter()
            .enumerate()
            .find(|(_, fill)| fill.record_type == record_type && fill.field == field.name);
        let Some((index, fill)) = found else {
            return Err(MetaError::MissingFill {
                record_type: record_type.to_owned(),
                field: field.name.clone(),
            });
        };
        mark(&mut self.fills_used, index);
        let literal = match &fill.value {
            FillValue::Default(literal) | FillValue::Backfill(literal) => literal,
        };
        check_literal(record_type, field, literal)?;
        Ok(fill.value.clone())
    }

    /// Refuses `loss` unless the options allow it.
    ///
    /// # Errors
    /// [`MetaError::LossNotAllowed`] naming the change.
    pub(crate) fn require_allowed(&mut self, loss: DataLoss) -> Result<(), MetaError> {
        match self.options.allow.iter().position(|allowed| *allowed == loss) {
            Some(index) => {
                mark(&mut self.allow_used, index);
                Ok(())
            }
            None => Err(MetaError::LossNotAllowed(loss)),
        }
    }

    /// Refuses the first option the migration did not use.
    ///
    /// # Errors
    /// [`MetaError::UnusedFill`] or [`MetaError::UnusedAllow`].
    pub(crate) fn finish(self) -> Result<(), MetaError> {
        let unused_fill = self.options.fills.iter().zip(&self.fills_used).find(|(_, used)| !**used);
        if let Some((fill, _)) = unused_fill {
            return Err(MetaError::UnusedFill {
                record_type: fill.record_type.clone(),
                field: fill.field.clone(),
            });
        }
        let unused_allow =
            self.options.allow.iter().zip(&self.allow_used).find(|(_, used)| !**used);
        match unused_allow {
            Some((loss, _)) => Err(MetaError::UnusedAllow(loss.clone())),
            None => Ok(()),
        }
    }
}

fn mark(used: &mut [bool], index: usize) {
    if let Some(flag) = used.get_mut(index) {
        *flag = true;
    }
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
fn check_literal(record_type: &str, field: &Field, literal: &Literal) -> Result<(), MetaError> {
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

    fn use_of(options: &AlterOptions) -> OptionUse<'_> {
        OptionUse::new(options)
    }

    #[test]
    fn a_missing_fill_names_record_type_and_field() {
        let options = AlterOptions::new();
        let error = use_of(&options).fill("item", &Field::int("qty", "Qty")).unwrap_err();
        assert_eq!(
            error,
            MetaError::MissingFill { record_type: "item".to_owned(), field: "qty".to_owned() }
        );
    }

    #[test]
    fn a_fill_of_the_wrong_type_is_refused() {
        let options =
            AlterOptions::new().fill("item", "qty", FillValue::Default(Literal::Text("1".into())));
        let error = use_of(&options).fill("item", &Field::int("qty", "Qty")).unwrap_err();
        assert!(matches!(error, MetaError::InvalidFill { .. }), "{error:?}");
    }

    #[test]
    fn text_longer_than_the_field_is_refused() {
        let field = Field::new("code", "Code", FieldKind::Data { max_length: 2 });
        let options = AlterOptions::new().fill(
            "item",
            "code",
            FillValue::Backfill(Literal::Text("abc".into())),
        );
        let error = use_of(&options).fill("item", &field).unwrap_err();
        assert!(matches!(error, MetaError::InvalidFill { .. }), "{error:?}");
    }

    #[test]
    fn an_unused_option_is_refused() {
        let loss = DataLoss::DropField { record_type: "item".to_owned(), field: "qty".to_owned() };
        let options = AlterOptions::new().allow(loss.clone());
        assert_eq!(use_of(&options).finish(), Err(MetaError::UnusedAllow(loss)));
    }

    #[test]
    fn literals_become_sql() {
        assert_eq!(literal_sql(&Literal::Text("O'Brien".into())), "'O''Brien'");
        assert_eq!(literal_sql(&Literal::Int(-3)), "-3");
        assert_eq!(literal_sql(&Literal::Bool(true)), "true");
    }
}
