// SPDX-License-Identifier: AGPL-3.0-only
//! The tables a schema stands for, in the order [`crate::create_tables`] creates them, so two
//! schemas can be compared table by table.

use crate::ddl::TableBuilder;
use crate::definition::{Field, FieldKind, RecordKind, RecordType};
use crate::error::MetaError;
use crate::ident::SqlIdent;
use crate::schema::Schema;

/// One table: a record type's own, or the child table of one of its table fields.
pub(crate) struct TableSpec<'s> {
    /// The table's name.
    pub(crate) name: SqlIdent,
    /// The record type the table belongs to (for a child table, the parent).
    pub(crate) owner: &'s RecordType,
    /// The record type whose fields are the table's columns (for a child table, the child record
    /// type).
    pub(crate) columns_from: &'s RecordType,
    /// For a child table: the parent's table and the table field.
    pub(crate) child_of: Option<(SqlIdent, &'s Field)>,
}

/// Every table of `schema`: each record type that is not a child, followed by its child tables.
///
/// # Errors
/// [`MetaError`] if a name fails the identifier check or a child record type is missing; neither
/// can happen for a schema built by [`Schema::new`].
pub(crate) fn tables(schema: &Schema) -> Result<Vec<TableSpec<'_>>, MetaError> {
    let mut tables = Vec::new();
    for record_type in schema.record_types().iter().filter(|record_type| !record_type.is_child()) {
        let table = SqlIdent::new("record type", &record_type.name)?;
        tables.push(TableSpec {
            name: table.clone(),
            owner: record_type,
            columns_from: record_type,
            child_of: None,
        });
        for field in record_type.fields() {
            if let FieldKind::Table { child } = &field.kind {
                let field_ident = SqlIdent::new("field", &field.name)?;
                tables.push(TableSpec {
                    name: SqlIdent::child_table(&table, &field_ident)?,
                    owner: record_type,
                    columns_from: schema.require(child)?,
                    child_of: Some((table.clone(), field)),
                });
            }
        }
    }
    Ok(tables)
}

/// The `CREATE TABLE` statement of a table that does not exist yet, followed by its row-level
/// security and, for a record type that takes attachments, the trigger that deletes them with
/// their records, built by the same code as [`crate::create_tables`]; its link foreign keys go to
/// `foreign_keys`, to be added once every table exists.
///
/// # Errors
/// [`MetaError::UnsupportedChange`] for a record kind this module does not create tables for.
pub(crate) fn create_table(
    spec: &TableSpec<'_>,
    foreign_keys: &mut Vec<String>,
) -> Result<String, MetaError> {
    let mut builder = match (&spec.child_of, &spec.owner.kind) {
        (Some((parent, _)), _) => TableBuilder::child(spec.name.clone(), parent),
        (None, RecordKind::Standalone { .. }) => {
            TableBuilder::standalone(spec.name.clone()).attachments_of(spec.owner)
        }
        (None, RecordKind::Single) => TableBuilder::single(spec.name.clone()),
        (None, RecordKind::Child) => {
            return Err(MetaError::UnsupportedChange {
                record_type: spec.owner.name.clone(),
                change: "it is new and of a kind whose table the migration cannot create yet",
            });
        }
    };
    builder.add_fields(spec.columns_from, foreign_keys)?;
    Ok(builder.finish())
}
