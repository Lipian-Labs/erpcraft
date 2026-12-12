// SPDX-License-Identifier: AGPL-3.0-only
//! [`Shape`]: a record type as the SQL sees it, built once per operation from the checked schema:
//! its table, a [`Column`] per field that has one, and a [`ChildTable`] per table field. Every
//! identifier here is an `erpcraft_meta::SqlIdent` the schema handed out, so nothing a request
//! carries can reach the SQL text.

use erpcraft_meta::{Field, FieldKind, RecordType, Schema, SqlIdent};

use crate::error::RecordError;

/// How a column's value is stored, read and bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ColumnKind {
    /// Data, text and select fields: text.
    Text,
    /// Int fields: a `bigint`.
    Int,
    /// Money: a `bigint` of minor units, travelling as a decimal string.
    Money,
    /// Check fields: a `boolean`, never empty.
    Bool,
    /// Date fields: a `date`, travelling as `YYYY-MM-DD`.
    Date,
    /// A link: the target's id, travelling as its name. Holds the target's table.
    Link(SqlIdent),
}

/// One field with a column.
#[derive(Debug, Clone)]
pub(crate) struct Column<'s> {
    /// The field's definition.
    pub(crate) field: &'s Field,
    /// Its column.
    pub(crate) ident: SqlIdent,
    /// How its value is stored.
    pub(crate) kind: ColumnKind,
}

/// One table field: its rows' table and their columns.
#[derive(Debug, Clone)]
pub(crate) struct ChildTable<'s> {
    /// The table field.
    pub(crate) field: &'s Field,
    /// The table holding its rows (`parent__field`).
    pub(crate) table: SqlIdent,
    /// The columns of the child record type.
    pub(crate) columns: Vec<Column<'s>>,
}

/// A standalone or single record type, ready to be read and written.
#[derive(Debug, Clone)]
pub(crate) struct Shape<'s> {
    /// The definition.
    pub(crate) record_type: &'s RecordType,
    /// Its table.
    pub(crate) table: SqlIdent,
    /// Its fields that have a column, in form order.
    pub(crate) columns: Vec<Column<'s>>,
    /// Its table fields, in form order.
    pub(crate) children: Vec<ChildTable<'s>>,
}

impl<'s> Shape<'s> {
    /// The shape of record type `name` of `schema`.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`] if the schema lacks it or it is a child record type;
    /// [`RecordError::Schema`] if an identifier is refused (it cannot be, for a checked schema).
    pub(crate) fn of(schema: &'s Schema, name: &str) -> Result<Self, RecordError> {
        let record_type = match schema.get(name) {
            Some(found) if !found.is_child() => found,
            _ => return Err(RecordError::UnknownRecordType(name.to_owned())),
        };
        let table = schema.table_ident(name)?;
        let columns = columns_of(schema, record_type)?;
        let mut children = Vec::new();
        for field in record_type.fields() {
            if let FieldKind::Table { child } = &field.kind {
                let child_type = schema
                    .get(child)
                    .ok_or_else(|| RecordError::UnknownRecordType(child.clone()))?;
                children.push(ChildTable {
                    field,
                    table: schema.child_table_ident(name, &field.name)?,
                    columns: columns_of(schema, child_type)?,
                });
            }
        }
        Ok(Self { record_type, table, columns, children })
    }

    /// `true` for a single record type: one record per tenant, no id, no name.
    pub(crate) fn is_single(&self) -> bool {
        self.record_type.is_single()
    }

    /// The record type's name.
    pub(crate) fn name(&self) -> &'s str {
        &self.record_type.name
    }
}

/// The columns of `record_type`'s fields, in form order; table fields have none.
fn columns_of<'s>(
    schema: &'s Schema,
    record_type: &'s RecordType,
) -> Result<Vec<Column<'s>>, RecordError> {
    let mut columns = Vec::new();
    for field in record_type.fields() {
        let kind = match &field.kind {
            FieldKind::Data { .. } | FieldKind::Text | FieldKind::Select { .. } => ColumnKind::Text,
            FieldKind::Int => ColumnKind::Int,
            FieldKind::Currency { .. } => ColumnKind::Money,
            FieldKind::Check { .. } => ColumnKind::Bool,
            FieldKind::Date => ColumnKind::Date,
            FieldKind::Link { target } => ColumnKind::Link(schema.table_ident(target)?),
            FieldKind::Table { .. } => continue,
        };
        let ident = schema.column_ident(&record_type.name, &field.name)?;
        columns.push(Column { field, ident, kind });
    }
    Ok(columns)
}

#[cfg(test)]
pub(crate) mod tests {
    use erpcraft_meta::NamingRule;

    use super::*;

    /// A small made-up schema: an order with a link, money, a date, a check, a select and rows
    /// that link too; and a single record type.
    pub(crate) fn sample_schema() -> Schema {
        let party = RecordType::standalone(
            "party",
            "Party",
            NamingRule::Field { field: "party_name".to_owned() },
        )
        .plural("parties")
        .section(None, vec![Field::data("party_name", "Party Name").required().unique()]);
        let line = RecordType::child("order_line", "Order Line").section(
            None,
            vec![Field::link("party", "Party", "party"), Field::int("qty", "Qty").required()],
        );
        let order = RecordType::standalone("order", "Order", NamingRule::Custom).section(
            None,
            vec![
                Field::new("code", "Code", FieldKind::Data { max_length: 5 }).required(),
                Field::link("party", "Party", "party").required(),
                Field::link("currency", "Currency", "party"),
                Field::currency("total", "Total", "currency"),
                Field::date("due", "Due"),
                Field::check("paid", "Paid", false),
                Field::select("kind", "Kind", &["In", "Out"]),
                Field::text("notes", "Notes"),
                Field::int("seen", "Seen").read_only(),
                Field::table("lines", "Lines", "order_line"),
            ],
        );
        let settings = RecordType::single("settings", "Settings")
            .section(None, vec![Field::link("home", "Home", "party")]);
        Schema::new(vec![party, line, order, settings]).unwrap()
    }

    /// A job whose rows have a read-only field (`checked_by`), and whose `history` table field
    /// is read-only as a whole.
    pub(crate) fn read_only_schema() -> Schema {
        let line = RecordType::child("job_line", "Job Line").section(
            None,
            vec![
                Field::int("qty", "Qty").required(),
                Field::int("checked_by", "Checked By").read_only(),
            ],
        );
        let note = RecordType::child("job_note", "Job Note")
            .section(None, vec![Field::text("note", "Note")]);
        let job = RecordType::standalone("job", "Job", NamingRule::Custom).section(
            None,
            vec![
                Field::data("code", "Code").required(),
                Field::table("lines", "Lines", "job_line"),
                Field::table("history", "History", "job_note").read_only(),
            ],
        );
        Schema::new(vec![line, note, job]).unwrap()
    }

    /// A company named by its abbreviation, and a voucher named by a numbering series that takes
    /// the company's abbreviation and a data, an int and a date field; `notes` is a text field,
    /// which no series may take.
    pub(crate) fn series_schema() -> Schema {
        let company = RecordType::standalone(
            "company",
            "Company",
            NamingRule::Field { field: "abbr".to_owned() },
        )
        .plural("companies")
        .section(
            None,
            vec![
                Field::new("abbr", "Abbr", FieldKind::Data { max_length: 10 }).required().unique(),
            ],
        );
        let pattern = "ABBR.-.{code}.-.{line}.-.{due}.-.####".to_owned();
        let voucher =
            RecordType::standalone("voucher", "Voucher", NamingRule::Series { prefix: pattern })
                .section(
                    None,
                    vec![
                        Field::link("company", "Company", "company"),
                        Field::new("code", "Code", FieldKind::Data { max_length: 5 }),
                        Field::int("line", "Line"),
                        Field::date("due", "Due"),
                        Field::text("notes", "Notes"),
                    ],
                );
        Schema::new(vec![company, voucher]).unwrap()
    }

    #[test]
    fn every_field_but_a_table_has_a_column_and_tables_have_their_own() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let names: Vec<&str> = shape.columns.iter().map(|c| c.ident.as_str()).collect();
        assert_eq!(
            names,
            ["code", "party", "currency", "total", "due", "paid", "kind", "notes", "seen"]
        );
        let child = shape.children.first().unwrap();
        assert_eq!(child.table.as_str(), "order__lines");
        assert_eq!(child.columns.len(), 2);
        let party = shape.columns.get(1).unwrap();
        assert!(matches!(&party.kind, ColumnKind::Link(target) if target.as_str() == "party"));
    }

    #[test]
    fn a_child_or_missing_record_type_has_no_shape() {
        let schema = sample_schema();
        for name in ["order_line", "nothing"] {
            assert!(matches!(Shape::of(&schema, name), Err(RecordError::UnknownRecordType(_))));
        }
        assert!(Shape::of(&schema, "settings").unwrap().is_single());
    }
}
