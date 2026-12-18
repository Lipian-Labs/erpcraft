// SPDX-License-Identifier: AGPL-3.0-only
//! What the caller tells [`crate::alter_tables`]: values for columns that become `NOT NULL` on
//! tables that may hold rows, the record types and fields that were renamed, and the changes that
//! lose data it may make.
//!
//! Every option names one field (or record type) and must be used by the migration it is given
//! for: an option nothing needs is refused, so a typo cannot pass unnoticed.

use std::fmt;

use crate::alter::literal::Literal;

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
    /// Like [`FillValue::Backfill`], but each row gets the value of another column of the same
    /// row: the field named here, of the same record type, by its name in the new schema. That
    /// field must be a column the table already has, required (so no row is empty), keeping its
    /// values through this migration, and of a type whose every value fits the filled field.
    CopyFrom {
        /// The field whose column is copied.
        field: String,
    },
}

/// A value for one field that becomes `NOT NULL` on a table that already exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The record type that holds the field, by its name in the new schema: for a child table,
    /// the child record type, so the value applies to every table built from it.
    pub record_type: String,
    /// The field.
    pub field: String,
    /// The value and how it is written.
    pub value: FillValue,
}

/// A record type or field kept under a new name: its table or column is renamed, with every name
/// derived from it, instead of being dropped and added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rename {
    /// A record type: its table, its child tables, and the links that point at it.
    RecordType {
        /// The name in the old schema.
        from: String,
        /// The name in the new schema.
        to: String,
    },
    /// A field: its column, or for a table field its child table.
    Field {
        /// The record type that holds the field, by its name in the new schema (for a child
        /// table's column, the child record type, so the rename applies to every table built
        /// from it).
        record_type: String,
        /// The field's name in the old schema.
        from: String,
        /// The field's name in the new schema.
        to: String,
    },
}

impl fmt::Display for Rename {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RecordType { from, to } => write!(f, "record type `{from}` to `{to}`"),
            Self::Field { record_type, from, to } => {
                write!(f, "field `{record_type}.{from}` to `{record_type}.{to}`")
            }
        }
    }
}

/// A change that loses stored data, refused unless [`AlterOptions::allow`] names it.
///
/// A drop names the record type and field as the old schema has them (they exist only there); a
/// narrowing or a type change names them as the new schema has them, since a rename runs first.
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
    /// Record types and fields kept under a new name.
    pub renames: Vec<Rename>,
    /// The changes that lose data the migration may make.
    pub allow: Vec<DataLoss>,
}

impl AlterOptions {
    /// No fills, no renames and no lossy changes.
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

    /// Renames record type `from` (old schema) to `to` (new schema).
    #[must_use]
    pub fn rename_record_type(mut self, from: &str, to: &str) -> Self {
        self.renames.push(Rename::RecordType { from: from.to_owned(), to: to.to_owned() });
        self
    }

    /// Renames field `from` of `record_type` to `to`; `record_type` is named as the new schema
    /// names it.
    #[must_use]
    pub fn rename_field(mut self, record_type: &str, from: &str, to: &str) -> Self {
        self.renames.push(Rename::Field {
            record_type: record_type.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_name_both_sides() {
        let options =
            AlterOptions::new().rename_record_type("item", "goods").rename_field("goods", "a", "b");
        let shown: Vec<String> = options.renames.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["record type `item` to `goods`", "field `goods.a` to `goods.b`"]);
    }
}
