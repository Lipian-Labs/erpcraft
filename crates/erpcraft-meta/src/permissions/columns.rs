// SPDX-License-Identifier: AGPL-3.0-only
//! The table and link columns of a record type as checked SQL identifiers, for the code that
//! builds permission filters and loads the values a permission decision reads.
//!
//! Only a [`Schema`] hands these out, so every identifier in such SQL comes from a checked
//! definition and never from a request.

use crate::definition::FieldKind;
use crate::error::MetaError;
use crate::ident::SqlIdent;
use crate::schema::Schema;

/// A link field of a record type and its column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkColumn {
    /// The field's name.
    pub field: String,
    /// The record type it links to.
    pub target: String,
    /// The field's column, checked.
    pub column: SqlIdent,
}

impl Schema {
    /// The table of standalone record type `record_type`.
    ///
    /// # Errors
    /// [`MetaError::UnknownRecordType`] if the schema has no such record type, and
    /// [`MetaError::ChildHasNoListView`] for a child record type, whose rows live in their
    /// parent's child tables.
    pub fn table_ident(&self, record_type: &str) -> Result<SqlIdent, MetaError> {
        let found = self.require(record_type)?;
        if found.is_child() {
            return Err(MetaError::ChildHasNoListView(record_type.to_owned()));
        }
        SqlIdent::new("record type", &found.name)
    }

    /// The link fields of `record_type`, in form order, with their columns.
    ///
    /// # Errors
    /// [`MetaError::UnknownRecordType`] if the schema has no such record type.
    pub fn link_columns(&self, record_type: &str) -> Result<Vec<LinkColumn>, MetaError> {
        let found = self.require(record_type)?;
        let mut links = Vec::new();
        for field in found.fields() {
            if let FieldKind::Link { target } = &field.kind {
                links.push(LinkColumn {
                    field: field.name.clone(),
                    target: target.clone(),
                    column: SqlIdent::new("field", &field.name)?,
                });
            }
        }
        Ok(links)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule, RecordType};

    fn schema() -> Schema {
        let company = RecordType::standalone("company", "Company", NamingRule::Custom)
            .section(None, vec![Field::link("parent_company", "Parent", "company")]);
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
        let order = RecordType::standalone("order", "Order", NamingRule::Custom).section(
            None,
            vec![
                Field::data("title", "Title"),
                Field::link("company", "Company", "company"),
                Field::table("rows", "Rows", "row"),
            ],
        );
        Schema::new(vec![company, row, order]).unwrap()
    }

    #[test]
    fn link_columns_are_the_link_fields_quoted() {
        let links = schema().link_columns("order").unwrap();
        assert_eq!(links.len(), 1);
        let link = links.first().unwrap();
        assert_eq!((link.field.as_str(), link.target.as_str()), ("company", "company"));
        assert_eq!(link.column.quoted(), "\"company\"");
    }

    #[test]
    fn table_ident_refuses_unknown_and_child_record_types() {
        let schema = schema();
        assert_eq!(schema.table_ident("order").unwrap().quoted(), "\"order\"");
        assert!(matches!(schema.table_ident("nothing"), Err(MetaError::UnknownRecordType(_))));
        assert!(matches!(schema.table_ident("row"), Err(MetaError::ChildHasNoListView(_))));
    }
}
