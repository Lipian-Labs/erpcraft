// SPDX-License-Identifier: AGPL-3.0-only
//! The changes to one table that exists in both schemas, field by field.
//!
//! Fields are matched by name, through the renames in the options: a renamed field is its column
//! renamed (with the names derived from it), then compared with the new field like any kept one.
//! Only fields with a column count (a table field's rows live in a child table, compared as a
//! table of its own). A field renamed without a rename in the options is a dropped one and a new
//! one.

use crate::alter::copy_fill::copy_source;
use crate::alter::field_sql::{FieldSql, is_not_null, needs_fill};
use crate::alter::kind_change::{KindChange, kind_change};
use crate::alter::literal::literal_sql;
use crate::alter::names::{column_check, unique_key};
use crate::alter::option_use::OptionUse;
use crate::alter::options::{DataLoss, FillValue};
use crate::alter::plan::Plan;
use crate::alter::rename_sql::rename_field;
use crate::alter::renames::Renames;
use crate::alter::tables::TableSpec;
use crate::definition::Field;
use crate::error::MetaError;
use crate::ident::SqlIdent;

/// A fill as the SQL it writes.
enum FillSql {
    /// A literal, written as the new column's default and dropped again.
    Default(String),
    /// A literal or a column of the same row, written by an `UPDATE`.
    Update(String),
}

impl FillSql {
    /// The value as SQL, for an `UPDATE` of a column's empty rows.
    fn value(&self) -> &str {
        match self {
            Self::Default(value) | Self::Update(value) => value,
        }
    }
}

/// The changes to one kept table, gathered into the migration's [`Plan`].
pub(crate) struct TableDiff<'a, 'o> {
    old: &'a TableSpec<'a>,
    new: &'a TableSpec<'a>,
    /// The table's name now; any rename of the table has run before these statements.
    table: &'a SqlIdent,
    /// The record type whose fields are the columns now (named in fills and errors).
    record_type: &'a str,
    /// The record type whose fields were the columns (named when a field is dropped).
    old_record_type: &'a str,
    renames: &'a Renames<'o>,
    uses: &'a mut OptionUse<'o>,
    plan: &'a mut Plan,
}

impl<'a, 'o> TableDiff<'a, 'o> {
    /// Compares the columns of `old` and `new`, two versions of one table, into `plan`.
    ///
    /// # Errors
    /// [`MetaError`] for a change that needs a value or a permission the options do not give.
    pub(crate) fn run(
        (old, new): (&'a TableSpec<'a>, &'a TableSpec<'a>),
        renames: &'a Renames<'o>,
        (uses, plan): (&'a mut OptionUse<'o>, &'a mut Plan),
    ) -> Result<(), MetaError> {
        let mut diff = Self {
            old,
            new,
            table: &new.name,
            record_type: &new.columns_from.name,
            old_record_type: &old.columns_from.name,
            renames,
            uses,
            plan,
        };
        diff.new_fields()?;
        diff.dropped_fields()
    }

    /// Every field of the new table: renamed and changed if the old table had it, added if not.
    fn new_fields(&mut self) -> Result<(), MetaError> {
        let (old, new) = (self.old, self.new);
        for field in new.columns_from.fields() {
            let Some(new_sql) = FieldSql::of(self.table, field)? else { continue };
            let old_name = self.renames.field_from(self.record_type, &field.name);
            match column_field(old, old_name)? {
                Some((old_field, old_sql)) => {
                    let tables = (&old.name, self.table);
                    rename_field(tables, (&old_sql, &new_sql.column), &mut self.plan.renames)?;
                    self.change_column(old_field, (field, &new_sql))?;
                }
                None => self.add_column(field, &new_sql)?,
            }
        }
        Ok(())
    }

    /// Every column of the old table that the new one lacks, dropped.
    fn dropped_fields(&mut self) -> Result<(), MetaError> {
        let (old, new) = (self.old, self.new);
        for old_field in old.columns_from.fields() {
            let Some(old_sql) = FieldSql::of(&old.name, old_field)? else { continue };
            let new_name = self.renames.field_to(self.record_type, &old_field.name);
            if column_field(new, new_name)?.is_none() {
                self.drop_column(old_field, &old_sql.column)?;
            }
        }
        Ok(())
    }

    fn alter(&self, action: &str) -> String {
        format!("ALTER TABLE {} {action};", self.table.quoted())
    }

    fn alter_column(&self, column: &SqlIdent, action: &str) -> String {
        self.alter(&format!("ALTER COLUMN {} {action}", column.quoted()))
    }

    fn drop_column(&mut self, field: &Field, column: &SqlIdent) -> Result<(), MetaError> {
        self.uses.require_allowed(DataLoss::DropField {
            record_type: self.old_record_type.to_owned(),
            field: field.name.clone(),
        })?;
        // Postgres drops the column's unique key, check and foreign key with it.
        let statement = self.alter(&format!("DROP COLUMN {}", column.quoted()));
        self.plan.drops.push(statement);
        Ok(())
    }

    /// The caller's value for `field`, which becomes `NOT NULL`, as SQL.
    fn fill_sql(&mut self, field: &Field) -> Result<FillSql, MetaError> {
        Ok(match self.uses.fill(self.record_type, field)? {
            FillValue::Default(literal) => FillSql::Default(literal_sql(&literal)),
            FillValue::Backfill(literal) => FillSql::Update(literal_sql(&literal)),
            FillValue::CopyFrom { field: source } => {
                let column = copy_source((self.old, self.new), self.renames, (field, &source))?;
                FillSql::Update(column.quoted())
            }
        })
    }

    /// A column the table did not have, safe on a table that holds rows.
    fn add_column(&mut self, field: &Field, sql: &FieldSql) -> Result<(), MetaError> {
        if needs_fill(field) {
            let fill = self.fill_sql(field)?;
            self.add_filled_column(sql, &fill);
        } else {
            let statement = self.alter(&format!("ADD COLUMN {}", sql.definition));
            self.plan.changes.push(statement);
        }
        for constraint in sql.unique.iter().chain(&sql.check) {
            let statement = self.alter(&format!("ADD {constraint}"));
            self.plan.changes.push(statement);
        }
        self.plan.foreign_keys.extend(sql.foreign_key.iter().cloned());
        Ok(())
    }

    /// A new `NOT NULL` column with no default of its own: existing rows get the caller's value
    /// first, and the column ends as `create_tables` writes it (no default).
    fn add_filled_column(&mut self, sql: &FieldSql, fill: &FillSql) {
        let base = format!("{} {}", sql.column.quoted(), sql.sql_type);
        let statements = match fill {
            FillSql::Default(value) => vec![
                self.alter(&format!("ADD COLUMN {base} NOT NULL DEFAULT {value}")),
                self.alter_column(&sql.column, "DROP DEFAULT"),
            ],
            FillSql::Update(value) => vec![
                self.alter(&format!("ADD COLUMN {base}")),
                format!("UPDATE {} SET {} = {value};", self.table.quoted(), sql.column.quoted()),
                self.alter_column(&sql.column, "SET NOT NULL"),
            ],
        };
        self.plan.changes.extend(statements);
    }

    /// A column in both versions of the table, already under its new name.
    fn change_column(
        &mut self,
        old: &Field,
        (new, sql): (&Field, &FieldSql),
    ) -> Result<(), MetaError> {
        let record_type = self.record_type.to_owned();
        let field = new.name.clone();
        let column = &sql.column;
        let old_kind = self.renames.kind_to(self.record_type, &old.kind);
        let statement = match kind_change(&old_kind, &new.kind) {
            KindChange::Same => None,
            KindChange::Widen => Some(self.alter_column(column, &format!("TYPE {}", sql.sql_type))),
            KindChange::Narrow(length) => {
                self.uses.require_allowed(DataLoss::NarrowField { record_type, field })?;
                let quoted = column.quoted();
                let using = format!("TYPE {} USING left({quoted}, {length})", sql.sql_type);
                Some(self.alter_column(column, &using))
            }
            KindChange::Options => {
                self.replace_check(sql)?;
                None
            }
            KindChange::Default(default) => {
                Some(self.alter_column(column, &format!("SET DEFAULT {default}")))
            }
            KindChange::Other => {
                self.uses.require_allowed(DataLoss::ChangeFieldType { record_type, field })?;
                let drop = self.alter(&format!("DROP COLUMN {}", column.quoted()));
                self.plan.drops.push(drop);
                return self.add_column(new, sql);
            }
        };
        self.plan.changes.extend(statement);
        self.change_nullability(old, new, column)?;
        self.change_unique(old, sql)
    }

    /// A select field's options changed: its check is dropped and the new one added.
    fn replace_check(&mut self, sql: &FieldSql) -> Result<(), MetaError> {
        let check = sql.check.as_ref().ok_or_else(|| self.unexpected())?;
        let name = column_check(self.table, sql.column.as_str())?;
        let drop = self.alter(&format!("DROP CONSTRAINT {}", name.quoted()));
        self.plan.drops.push(drop);
        let add = self.alter(&format!("ADD {check}"));
        self.plan.changes.push(add);
        Ok(())
    }

    fn change_nullability(
        &mut self,
        old: &Field,
        new: &Field,
        column: &SqlIdent,
    ) -> Result<(), MetaError> {
        match (is_not_null(old), is_not_null(new)) {
            (false, true) => {
                let fill = self.fill_sql(new)?;
                let quoted = column.quoted();
                let statement = format!(
                    "UPDATE {} SET {quoted} = {} WHERE {quoted} IS NULL;",
                    self.table.quoted(),
                    fill.value()
                );
                self.plan.changes.push(statement);
                let statement = self.alter_column(column, "SET NOT NULL");
                self.plan.changes.push(statement);
            }
            (true, false) => {
                let statement = self.alter_column(column, "DROP NOT NULL");
                self.plan.changes.push(statement);
            }
            _ => {}
        }
        Ok(())
    }

    fn change_unique(&mut self, old: &Field, sql: &FieldSql) -> Result<(), MetaError> {
        match (old.unique, &sql.unique) {
            (true, None) => {
                let name = unique_key(self.table, sql.column.as_str())?;
                let statement = self.alter(&format!("DROP CONSTRAINT {}", name.quoted()));
                self.plan.drops.push(statement);
            }
            (false, Some(unique)) => {
                let statement = self.alter(&format!("ADD {unique}"));
                self.plan.changes.push(statement);
            }
            _ => {}
        }
        Ok(())
    }

    fn unexpected(&self) -> MetaError {
        MetaError::UnsupportedChange {
            record_type: self.record_type.to_owned(),
            change: "a select field has no check in its table definition",
        }
    }
}

/// The field called `name` in `spec`'s columns, with its SQL on `spec`'s table, if it has a
/// column.
fn column_field<'s>(
    spec: &'s TableSpec<'s>,
    name: &str,
) -> Result<Option<(&'s Field, FieldSql)>, MetaError> {
    let Some(field) = spec.columns_from.field(name) else {
        return Ok(None);
    };
    Ok(FieldSql::of(&spec.name, field)?.map(|sql| (field, sql)))
}
