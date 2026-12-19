// SPDX-License-Identifier: AGPL-3.0-only
//! What [`crate::create_tables`] writes for one field, taken from the same code so a migration
//! adds exactly what a fresh `CREATE TABLE` would hold.

use crate::ddl::{TableBuilder, column_type};
use crate::definition::{Field, FieldKind};
use crate::error::MetaError;
use crate::ident::SqlIdent;

/// How a unique key line starts in `CREATE TABLE`.
const UNIQUE_PREFIX: &str = "UNIQUE ";

/// How a check line starts in `CREATE TABLE`.
const CHECK_PREFIX: &str = "CHECK ";

/// One field's column and constraints, as `create_tables` writes them for `table`.
pub(crate) struct FieldSql {
    /// The column's name.
    pub(crate) column: SqlIdent,
    /// The column's type, such as `VARCHAR(140)`.
    pub(crate) sql_type: String,
    /// The whole column line: name, type, and any `NOT NULL` and `DEFAULT`.
    pub(crate) definition: String,
    /// The per-tenant unique key, if the field is unique.
    pub(crate) unique: Option<String>,
    /// The check on the column's values (a select field's options).
    pub(crate) check: Option<String>,
    /// The `ALTER TABLE ... ADD FOREIGN KEY` statement of a link field.
    pub(crate) foreign_key: Option<String>,
}

impl FieldSql {
    /// The field's SQL on `table`; `None` for a table field, which has no column.
    ///
    /// # Errors
    /// [`MetaError`] if a name fails the identifier check, or if `create_tables` wrote a line this
    /// module does not know (so a new kind of line is never dropped silently).
    pub(crate) fn of(table: &SqlIdent, field: &Field) -> Result<Option<Self>, MetaError> {
        let Some(sql_type) = column_type(&field.kind) else {
            return Ok(None);
        };
        let mut builder = TableBuilder {
            table: table.clone(),
            columns: Vec::new(),
            constraints: Vec::new(),
            takes_attachments: false,
        };
        let mut foreign_keys = Vec::new();
        builder.add_field(field, &mut foreign_keys)?;
        let unknown = || MetaError::UnsupportedChange {
            record_type: table.as_str().to_owned(),
            change: "a field's table definition has a shape the migration does not know",
        };
        let mut lines = builder.columns.into_iter();
        let definition = lines.next().ok_or_else(unknown)?;
        if lines.next().is_some() || foreign_keys.len() > 1 {
            return Err(unknown());
        }
        let mut unique = None;
        let mut check = None;
        for constraint in builder.constraints {
            if constraint.starts_with(UNIQUE_PREFIX) && unique.is_none() {
                unique = Some(constraint);
            } else if constraint.starts_with(CHECK_PREFIX) && check.is_none() {
                check = Some(constraint);
            } else {
                return Err(unknown());
            }
        }
        let column = SqlIdent::new("field", &field.name)?;
        Ok(Some(Self {
            column,
            sql_type,
            definition,
            unique,
            check,
            foreign_key: foreign_keys.pop(),
        }))
    }
}

/// `true` if the field's column is `NOT NULL`: a check field always is (it has a default), any
/// other field when it is required. This is the rule `create_tables` writes the column by.
pub(crate) fn is_not_null(field: &Field) -> bool {
    matches!(field.kind, FieldKind::Check { .. }) || field.required
}

/// `true` if making the column `NOT NULL` needs a value for existing rows: a required field with
/// no default of its own.
pub(crate) fn needs_fill(field: &Field) -> bool {
    field.required && !matches!(field.kind, FieldKind::Check { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> SqlIdent {
        SqlIdent::new("record type", "item").unwrap()
    }

    #[test]
    fn a_table_field_has_no_column() {
        assert!(FieldSql::of(&table(), &Field::table("rows", "Rows", "row")).unwrap().is_none());
    }

    #[test]
    fn a_unique_select_has_its_column_key_and_check() {
        let field = Field::select("kind", "Kind", &["A", "B"]).required().unique();
        let sql = FieldSql::of(&table(), &field).unwrap().unwrap();
        assert_eq!(sql.definition, "\"kind\" VARCHAR(140) NOT NULL");
        assert_eq!(sql.unique.as_deref(), Some("UNIQUE (\"tenant_id\", \"kind\")"));
        assert_eq!(sql.check.as_deref(), Some("CHECK (\"kind\" IN ('A', 'B'))"));
        assert!(sql.foreign_key.is_none());
    }

    #[test]
    fn a_link_has_its_foreign_key() {
        let sql = FieldSql::of(&table(), &Field::link("owner", "Owner", "item")).unwrap().unwrap();
        assert_eq!(sql.definition, "\"owner\" BIGINT");
        assert!(sql.foreign_key.unwrap().starts_with("ALTER TABLE \"item\" ADD FOREIGN KEY"));
    }

    /// The nullability rule agrees with the column line `create_tables` writes, for every kind.
    #[test]
    fn not_null_follows_the_column_line() {
        let fields = [
            Field::data("a", "A"),
            Field::data("a", "A").required(),
            Field::check("a", "A", false),
            Field::int("a", "A").required(),
            Field::date("a", "A"),
        ];
        for field in fields {
            let sql = FieldSql::of(&table(), &field).unwrap().unwrap();
            assert_eq!(sql.definition.contains(" NOT NULL"), is_not_null(&field), "{field:?}");
        }
    }
}
