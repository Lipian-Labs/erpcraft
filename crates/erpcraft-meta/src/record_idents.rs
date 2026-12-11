// SPDX-License-Identifier: AGPL-3.0-only
//! The columns and child tables of a record type as checked SQL identifiers, for the code that
//! reads and writes records generically (`erpcraft-records`).
//!
//! Only a [`Schema`] hands these out, so every identifier in such SQL comes from a checked
//! definition and never from a request. [`Schema::table_ident`] and [`Schema::link_columns`]
//! (`permissions/columns.rs`) hand out the table and the link columns.

use crate::definition::FieldKind;
use crate::error::MetaError;
use crate::ident::SqlIdent;
use crate::schema::Schema;

impl Schema {
    /// The column of field `field` of record type `record_type` (standalone, single or child).
    ///
    /// # Errors
    /// [`MetaError::UnknownRecordType`] if the schema has no such record type, and
    /// [`MetaError::UnknownField`] if it has no such field or the field is a table field, which
    /// has no column.
    pub fn column_ident(&self, record_type: &str, field: &str) -> Result<SqlIdent, MetaError> {
        let found = self.require(record_type)?;
        let unknown = || MetaError::UnknownField {
            record_type: record_type.to_owned(),
            field: field.to_owned(),
        };
        let defined = found.field(field).ok_or_else(unknown)?;
        if matches!(defined.kind, FieldKind::Table { .. }) {
            return Err(unknown());
        }
        SqlIdent::new("field", &defined.name)
    }

    /// The table holding the rows of table field `field` of record type `record_type`
    /// (`<record_type>__<field>`).
    ///
    /// # Errors
    /// [`MetaError::UnknownRecordType`] if the schema has no such record type, and
    /// [`MetaError::UnknownField`] if it has no such table field.
    pub fn child_table_ident(
        &self,
        record_type: &str,
        field: &str,
    ) -> Result<SqlIdent, MetaError> {
        let found = self.require(record_type)?;
        let is_table = found
            .field(field)
            .is_some_and(|defined| matches!(defined.kind, FieldKind::Table { .. }));
        if !is_table {
            return Err(MetaError::UnknownField {
                record_type: record_type.to_owned(),
                field: field.to_owned(),
            });
        }
        let parent = SqlIdent::new("record type", &found.name)?;
        SqlIdent::child_table(&parent, &SqlIdent::new("field", field)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule, RecordType};

    fn schema() -> Schema {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("qty", "Qty")]);
        let order = RecordType::standalone("order", "Order", NamingRule::Custom).section(
            None,
            vec![Field::data("title", "Title"), Field::table("rows", "Rows", "row")],
        );
        Schema::new(vec![row, order]).unwrap()
    }

    #[test]
    fn columns_are_the_fields_quoted() {
        let schema = schema();
        assert_eq!(schema.column_ident("order", "title").unwrap().quoted(), "\"title\"");
        assert_eq!(schema.column_ident("row", "qty").unwrap().quoted(), "\"qty\"");
    }

    #[test]
    fn a_table_field_or_a_missing_one_has_no_column() {
        let schema = schema();
        for field in ["rows", "missing"] {
            assert!(matches!(
                schema.column_ident("order", field),
                Err(MetaError::UnknownField { .. })
            ));
        }
        assert!(matches!(
            schema.column_ident("nothing", "title"),
            Err(MetaError::UnknownRecordType(_))
        ));
    }

    #[test]
    fn a_table_fields_rows_live_in_parent_and_field() {
        let schema = schema();
        assert_eq!(schema.child_table_ident("order", "rows").unwrap().as_str(), "order__rows");
        assert!(matches!(
            schema.child_table_ident("order", "title"),
            Err(MetaError::UnknownField { .. })
        ));
    }
}
