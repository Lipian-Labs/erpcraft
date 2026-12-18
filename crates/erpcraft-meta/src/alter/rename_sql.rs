// SPDX-License-Identifier: AGPL-3.0-only
//! The statements that rename a table or a column, and after it every name Postgres derived from
//! the old one, so the renamed table ends with the names a fresh [`crate::create_tables`] of the
//! new schema would give it.
//!
//! Postgres keeps a constraint's name when its table or column is renamed, so each one built from
//! the old name is renamed by hand (an index behind a key follows its constraint). A foreign key
//! is named after the table and columns that hold it, never the table it references, so a link in
//! another table that points at a renamed table keeps its name; only its definition changes, which
//! Postgres does by itself. Postgres 18's named `NOT NULL` constraints are left as they are: the
//! catalogue comparisons do not read them and nothing drops them by name.

use crate::alter::field_sql::FieldSql;
use crate::alter::names::{
    TENANT_COLUMN, column_check, foreign_key, identity_sequence, primary_key, unique_key,
};
use crate::alter::tables::TableSpec;
use crate::definition::RecordKind;
use crate::error::MetaError;
use crate::ident::SqlIdent;

/// A standalone table's identity column, whose sequence is named after the table.
const ID_COLUMN: &str = "id";

/// The column every standalone table keeps its unique record name in.
const NAME_COLUMN: &str = "name";

/// A child table's column holding its parent's id.
const PARENT_COLUMN: &str = "parent";

/// A child table's row-number column, which carries a check of its own.
const IDX_COLUMN: &str = "idx";

/// The names a table has whatever its fields: its keys, its own checks and its identity
/// sequence.
struct TableNames {
    constraints: Vec<SqlIdent>,
    sequence: Option<SqlIdent>,
}

/// The table-wide names of `spec`'s table, were it called `table`.
fn table_names(spec: &TableSpec<'_>, table: &SqlIdent) -> Result<TableNames, MetaError> {
    let mut constraints = vec![primary_key(table)?];
    let mut sequence = None;
    match (&spec.child_of, &spec.owner.kind) {
        (Some(_), _) => {
            constraints.push(column_check(table, IDX_COLUMN)?);
            constraints.push(foreign_key(table, &[TENANT_COLUMN, PARENT_COLUMN])?);
        }
        (None, RecordKind::Standalone { .. }) => {
            constraints.push(unique_key(table, NAME_COLUMN)?);
            constraints.push(foreign_key(table, &[TENANT_COLUMN])?);
            sequence = Some(identity_sequence(table, ID_COLUMN)?);
        }
        (None, RecordKind::Single | RecordKind::Child) => {
            constraints.push(foreign_key(table, &[TENANT_COLUMN])?);
        }
    }
    Ok(TableNames { constraints, sequence })
}

/// `old`'s table renamed to `new`'s name, then its keys, checks and sequence renamed after it;
/// the names that come from its fields follow in [`rename_field`].
///
/// # Errors
/// [`MetaError`] only if a derived name failed the identifier check, which a checked schema
/// cannot cause.
pub(crate) fn rename_table(
    old: &TableSpec<'_>,
    new: &TableSpec<'_>,
    statements: &mut Vec<String>,
) -> Result<(), MetaError> {
    let table = new.name.quoted();
    statements.push(format!("ALTER TABLE {} RENAME TO {table};", old.name.quoted()));
    let was = table_names(old, &old.name)?;
    let is = table_names(old, &new.name)?;
    for (from, to) in was.constraints.iter().zip(&is.constraints) {
        push_constraint_rename(&new.name, (from, to), statements);
    }
    if let (Some(from), Some(to)) = (&was.sequence, &is.sequence)
        && from != to
    {
        statements.push(format!("ALTER SEQUENCE {} RENAME TO {};", from.quoted(), to.quoted()));
    }
    Ok(())
}

/// A field's column renamed from `old`'s (on table `tables.0`, as the old schema had it) to
/// `column` (on table `tables.1`, which by now is the table's name), then its unique key, check
/// and foreign key renamed after the new table and column. Writes nothing if neither changed.
///
/// # Errors
/// [`MetaError`] only if a derived name failed the identifier check, which a checked schema
/// cannot cause.
pub(crate) fn rename_field(
    (old_table, table): (&SqlIdent, &SqlIdent),
    (old, column): (&FieldSql, &SqlIdent),
    statements: &mut Vec<String>,
) -> Result<(), MetaError> {
    let old_column = old.column.as_str();
    if old_column != column.as_str() {
        statements.push(format!(
            "ALTER TABLE {} RENAME COLUMN {} TO {};",
            table.quoted(),
            old.column.quoted(),
            column.quoted()
        ));
    }
    let mut pairs = Vec::new();
    if old.unique.is_some() {
        pairs.push((unique_key(old_table, old_column)?, unique_key(table, column.as_str())?));
    }
    if old.check.is_some() {
        pairs.push((column_check(old_table, old_column)?, column_check(table, column.as_str())?));
    }
    if old.foreign_key.is_some() {
        let from = foreign_key(old_table, &[TENANT_COLUMN, old_column])?;
        pairs.push((from, foreign_key(table, &[TENANT_COLUMN, column.as_str()])?));
    }
    for (from, to) in &pairs {
        push_constraint_rename(table, (from, to), statements);
    }
    Ok(())
}

fn push_constraint_rename(
    table: &SqlIdent,
    (from, to): (&SqlIdent, &SqlIdent),
    statements: &mut Vec<String>,
) {
    if from != to {
        statements.push(format!(
            "ALTER TABLE {} RENAME CONSTRAINT {} TO {};",
            table.quoted(),
            from.quoted(),
            to.quoted()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alter::tables::tables;
    use crate::definition::{Field, NamingRule, RecordType};
    use crate::schema::Schema;

    fn ident(name: &str) -> SqlIdent {
        SqlIdent::new("test", name).unwrap()
    }

    #[test]
    fn a_renamed_standalone_table_takes_its_keys_and_sequence_along() {
        let item = |name: &str| {
            RecordType::standalone(name, "Item", NamingRule::Custom)
                .section(None, vec![Field::int("qty", "Qty")])
        };
        let old = Schema::new(vec![item("item")]).unwrap();
        let new = Schema::new(vec![item("goods")]).unwrap();
        let (old_tables, new_tables) = (tables(&old).unwrap(), tables(&new).unwrap());
        let mut statements = Vec::new();
        rename_table(&old_tables[0], &new_tables[0], &mut statements).unwrap();
        assert_eq!(
            statements,
            [
                "ALTER TABLE \"item\" RENAME TO \"goods\";",
                "ALTER TABLE \"goods\" RENAME CONSTRAINT \"item_pkey\" TO \"goods_pkey\";",
                "ALTER TABLE \"goods\" RENAME CONSTRAINT \"item_tenant_id_name_key\" TO \
             \"goods_tenant_id_name_key\";",
                "ALTER TABLE \"goods\" RENAME CONSTRAINT \"item_tenant_id_fkey\" TO \
             \"goods_tenant_id_fkey\";",
                "ALTER SEQUENCE \"item_id_seq\" RENAME TO \"goods_id_seq\";",
            ]
        );
    }

    #[test]
    fn a_renamed_column_takes_its_constraints_along() {
        let field = Field::link("owner", "Owner", "item").unique();
        let old = FieldSql::of(&ident("item"), &field).unwrap().unwrap();
        let mut statements = Vec::new();
        rename_field((&ident("item"), &ident("item")), (&old, &ident("holder")), &mut statements)
            .unwrap();
        assert_eq!(
            statements,
            [
                "ALTER TABLE \"item\" RENAME COLUMN \"owner\" TO \"holder\";",
                "ALTER TABLE \"item\" RENAME CONSTRAINT \"item_tenant_id_owner_key\" TO \
             \"item_tenant_id_holder_key\";",
                "ALTER TABLE \"item\" RENAME CONSTRAINT \"item_tenant_id_owner_fkey\" TO \
             \"item_tenant_id_holder_fkey\";",
            ]
        );
    }

    #[test]
    fn a_kept_column_on_a_kept_table_writes_nothing() {
        let field = Field::select("kind", "Kind", &["A"]);
        let old = FieldSql::of(&ident("item"), &field).unwrap().unwrap();
        let mut statements = Vec::new();
        rename_field((&ident("item"), &ident("item")), (&old, &ident("kind")), &mut statements)
            .unwrap();
        assert!(statements.is_empty(), "{statements:?}");
    }
}
