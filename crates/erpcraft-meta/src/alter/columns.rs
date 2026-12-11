// SPDX-License-Identifier: AGPL-3.0-only
//! The changes to one table that exists in both schemas, field by field.
//!
//! Fields are matched by name; only fields with a column count (a table field's rows live in a
//! child table, compared as a table of its own). A renamed field is a dropped one and a new one.

use crate::alter::field_sql::{FieldSql, is_not_null, needs_fill};
use crate::alter::names::{column_check, unique_key};
use crate::alter::options::{DataLoss, FillValue, Literal, OptionUse, literal_sql};
use crate::alter::plan::Plan;
use crate::alter::tables::TableSpec;
use crate::definition::{Field, FieldKind};
use crate::error::MetaError;
use crate::ident::SqlIdent;

/// How a field's kind changed, for a field kept under the same name.
enum KindChange {
    /// Same kind and parameters.
    Same,
    /// A data field got longer.
    Widen,
    /// A data field got shorter, to this many characters.
    Narrow(u16),
    /// A select field's options changed.
    Options,
    /// A check field's default changed to this.
    Default(bool),
    /// Anything else: a different type, a link to another target, money in another currency
    /// field.
    Other,
}

fn kind_change(old: &FieldKind, new: &FieldKind) -> KindChange {
    match (old, new) {
        _ if old == new => KindChange::Same,
        (FieldKind::Data { max_length: was }, FieldKind::Data { max_length: is }) if is > was => {
            KindChange::Widen
        }
        (FieldKind::Data { .. }, FieldKind::Data { max_length }) => KindChange::Narrow(*max_length),
        (FieldKind::Select { .. }, FieldKind::Select { .. }) => KindChange::Options,
        (FieldKind::Check { .. }, FieldKind::Check { default }) => KindChange::Default(*default),
        _ => KindChange::Other,
    }
}

/// The changes to one kept table, gathered into the migration's [`Plan`].
pub(crate) struct TableDiff<'a, 'o> {
    table: &'a SqlIdent,
    /// The record type whose fields are the columns now (named in fills and errors).
    record_type: &'a str,
    /// The record type whose fields were the columns (named when a field is dropped).
    old_record_type: &'a str,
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
        uses: &'a mut OptionUse<'o>,
        plan: &'a mut Plan,
    ) -> Result<(), MetaError> {
        let mut diff = Self {
            table: &new.name,
            record_type: &new.columns_from.name,
            old_record_type: &old.columns_from.name,
            uses,
            plan,
        };
        for field in new.columns_from.fields() {
            let Some(new_sql) = FieldSql::of(diff.table, field)? else { continue };
            match column_field(old, &field.name)? {
                Some((old_field, _)) => diff.change_column(old_field, (field, &new_sql))?,
                None => diff.add_column(field, &new_sql)?,
            }
        }
        for old_field in old.columns_from.fields() {
            let Some(old_sql) = FieldSql::of(diff.table, old_field)? else { continue };
            if column_field(new, &old_field.name)?.is_none() {
                diff.drop_column(old_field, &old_sql.column)?;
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

    /// A column the table did not have, safe on a table that holds rows.
    fn add_column(&mut self, field: &Field, sql: &FieldSql) -> Result<(), MetaError> {
        if needs_fill(field) {
            let fill = self.uses.fill(self.record_type, field)?;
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
    fn add_filled_column(&mut self, sql: &FieldSql, fill: &FillValue) {
        let base = format!("{} {}", sql.column.quoted(), sql.sql_type);
        let statements = match fill {
            FillValue::Default(literal) => vec![
                self.alter(&format!("ADD COLUMN {base} NOT NULL DEFAULT {}", literal_sql(literal))),
                self.alter_column(&sql.column, "DROP DEFAULT"),
            ],
            FillValue::Backfill(literal) => vec![
                self.alter(&format!("ADD COLUMN {base}")),
                format!(
                    "UPDATE {} SET {} = {};",
                    self.table.quoted(),
                    sql.column.quoted(),
                    literal_sql(literal)
                ),
                self.alter_column(&sql.column, "SET NOT NULL"),
            ],
        };
        self.plan.changes.extend(statements);
    }

    /// A column in both versions of the table.
    fn change_column(
        &mut self,
        old: &Field,
        (new, sql): (&Field, &FieldSql),
    ) -> Result<(), MetaError> {
        let record_type = self.record_type.to_owned();
        let field = new.name.clone();
        let column = &sql.column;
        let statement = match kind_change(&old.kind, &new.kind) {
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
        let name = column_check(self.table, &sql.column)?;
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
                let fill = self.uses.fill(self.record_type, new)?;
                let (FillValue::Default(literal) | FillValue::Backfill(literal)) = &fill;
                self.backfill_empty_rows(column, literal);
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

    fn backfill_empty_rows(&mut self, column: &SqlIdent, literal: &Literal) {
        let column = column.quoted();
        let statement = format!(
            "UPDATE {} SET {column} = {} WHERE {column} IS NULL;",
            self.table.quoted(),
            literal_sql(literal)
        );
        self.plan.changes.push(statement);
    }

    fn change_unique(&mut self, old: &Field, sql: &FieldSql) -> Result<(), MetaError> {
        match (old.unique, &sql.unique) {
            (true, None) => {
                let name = unique_key(self.table, &sql.column)?;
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

/// The field called `name` in `spec`'s columns, if it has a column.
fn column_field<'s>(
    spec: &'s TableSpec<'s>,
    name: &str,
) -> Result<Option<(&'s Field, FieldSql)>, MetaError> {
    let Some(field) = spec.columns_from.field(name) else {
        return Ok(None);
    };
    Ok(FieldSql::of(&spec.name, field)?.map(|sql| (field, sql)))
}
