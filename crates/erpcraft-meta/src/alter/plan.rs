// SPDX-License-Identifier: AGPL-3.0-only
//! [`alter_tables`]: the migration from one checked schema to the next.

use crate::alter::columns::TableDiff;
use crate::alter::option_use::OptionUse;
use crate::alter::options::{AlterOptions, DataLoss};
use crate::alter::rename_sql::rename_table;
use crate::alter::renames::Renames;
use crate::alter::tables::{TableSpec, create_table, tables};
use crate::definition::RecordKind;
use crate::error::MetaError;
use crate::ident::SqlIdent;
use crate::schema::Schema;

/// The migration's statements, gathered by phase so each runs after what it depends on.
#[derive(Default)]
pub(crate) struct Plan {
    /// Tables and columns renamed, each followed by the constraint and sequence names derived
    /// from it, first: everything after them names tables and columns as the new schema does.
    pub(crate) renames: Vec<String>,
    /// Columns and constraints dropped from tables that stay: dropping a link column drops its
    /// foreign key, so a table it pointed at can go next.
    pub(crate) drops: Vec<String>,
    /// Tables that go, dropped in one statement so tables that point at each other can go
    /// together.
    pub(crate) dropped_tables: Vec<SqlIdent>,
    /// New tables, in the order `create_tables` would create them.
    pub(crate) creates: Vec<String>,
    /// Columns added and changed on tables that stay, and their new constraints.
    pub(crate) changes: Vec<String>,
    /// Every new link's foreign key, last, once every table it may point at exists.
    pub(crate) foreign_keys: Vec<String>,
}

impl Plan {
    fn finish(self) -> String {
        let dropped = (!self.dropped_tables.is_empty()).then(|| {
            let names: Vec<String> = self.dropped_tables.iter().map(SqlIdent::quoted).collect();
            format!("DROP TABLE {};", names.join(", "))
        });
        let statements: Vec<String> = self
            .renames
            .into_iter()
            .chain(self.drops)
            .chain(dropped)
            .chain(self.creates)
            .chain(self.changes)
            .chain(self.foreign_keys)
            .collect();
        if statements.is_empty() {
            return String::new();
        }
        let mut sql = statements.join("\n\n");
        sql.push('\n');
        sql
    }
}

/// The SQL that turns the tables [`crate::create_tables`] made for `old` into the tables it would
/// make for `new`, on a database that may already hold rows.
///
/// The statements come in a fixed order: tables and columns renamed (each followed by the names
/// derived from it), columns and constraints dropped, tables dropped, tables created, columns
/// added and changed, then foreign keys; within each, the order of the record types and fields in
/// the schema. Everything after the renames is compared and written under the new names. The
/// output is plain SQL for one migration, which the migration runner wraps in a transaction; it
/// is empty when nothing in the tables changed (labels, sections and list-view flags have no SQL).
///
/// - A new record type gets its table (and child tables), and a new table field its child table,
///   exactly as `create_tables` writes them.
/// - A record type or field renamed in `options` keeps its table or column: it is renamed, with
///   its child tables, keys, checks, foreign keys and identity sequence, and links to a renamed
///   record type stay as they are.
/// - A new column is added so it is safe on a table that holds rows: nullable, or with its own
///   default (a check field), or, when it is required, filled from the value `options` gives for it
///   (a literal, or a copy of another column of the row) before it becomes `NOT NULL`. A field
///   that becomes required needs a value for its empty rows the same way.
/// - A longer data field widens its column; unique keys and select checks are added and dropped
///   under the names Postgres gives the ones `create_tables` writes; a check field's default
///   changes; a new link gets its foreign key.
/// - Dropping a record type or a field, shortening a data field and changing a field's type lose
///   data, so each needs a [`DataLoss`] in `options`.
///
/// # Errors
/// [`MetaError::InvalidRename`] for a rename that does not fit the two schemas,
/// [`MetaError::MissingFill`] or [`MetaError::InvalidFill`] for a column that becomes `NOT NULL`,
/// [`MetaError::LossNotAllowed`] for a lossy change the options do not allow,
/// [`MetaError::UnsupportedChange`] for a change no migration is generated for (a record type's
/// kind or naming rule), and [`MetaError::UnusedFill`] or [`MetaError::UnusedAllow`] for an option
/// this migration does not use.
pub fn alter_tables(
    old: &Schema,
    new: &Schema,
    options: &AlterOptions,
) -> Result<String, MetaError> {
    let renames = Renames::check(options, old, new)?;
    check_record_kinds(old, new, &renames)?;
    let old_tables = tables(old)?;
    let new_tables = tables(new)?;
    let mut uses = OptionUse::new(options);
    let mut plan = Plan::default();
    let pairs = TablePairs { old: &old_tables, new: &new_tables, renames: &renames };
    pairs.drop_tables(new, (&mut uses, &mut plan))?;
    for new_table in &new_tables {
        match pairs.old_of(new_table) {
            Some(old_table) => {
                if old_table.name != new_table.name {
                    rename_table(old_table, new_table, &mut plan.renames)?;
                }
                TableDiff::run((old_table, new_table), &renames, (&mut uses, &mut plan))?;
            }
            None => {
                let statement = create_table(new_table, &mut plan.foreign_keys)?;
                plan.creates.push(statement);
            }
        }
    }
    uses.finish()?;
    Ok(plan.finish())
}

/// Refuses a record type whose kind or naming rule changed (compared with the record type it was
/// renamed from, if any): no migration expresses that.
fn check_record_kinds(old: &Schema, new: &Schema, renames: &Renames<'_>) -> Result<(), MetaError> {
    for new_type in new.record_types() {
        let Some(old_type) = old.get(renames.record_type_from(&new_type.name)) else { continue };
        if old_type.kind == new_type.kind {
            continue;
        }
        let change = match (&old_type.kind, &new_type.kind) {
            (RecordKind::Standalone { .. }, RecordKind::Standalone { .. }) => {
                "its naming rule changed"
            }
            _ => "its kind changed",
        };
        return Err(MetaError::UnsupportedChange { record_type: new_type.name.clone(), change });
    }
    Ok(())
}

/// The tables of both schemas, paired through the renames.
struct TablePairs<'t, 's, 'o> {
    old: &'t [TableSpec<'s>],
    new: &'t [TableSpec<'s>],
    renames: &'t Renames<'o>,
}

impl<'t, 's> TablePairs<'t, 's, '_> {
    /// `true` if `old` and `new` are one table: the same record type's own table, or the child
    /// table of the same table field of the same record type, after renames. Without renames
    /// this is the same as equal names, since `__` cannot appear in a defined name.
    fn same_table(&self, old: &TableSpec<'_>, new: &TableSpec<'_>) -> bool {
        if self.renames.record_type_to(&old.owner.name) != new.owner.name {
            return false;
        }
        match (&old.child_of, &new.child_of) {
            (None, None) => true,
            (Some((_, old_field)), Some((_, new_field))) => {
                self.renames.field_to(&new.owner.name, &old_field.name) == new_field.name
            }
            _ => false,
        }
    }

    /// The old version of `new`, if the old schema has one.
    fn old_of(&self, new: &TableSpec<'_>) -> Option<&'t TableSpec<'s>> {
        self.old.iter().find(|old| self.same_table(old, new))
    }

    /// Every table of the old schema that the new one lacks, each allowed by `options`: a record
    /// type's own table by [`DataLoss::DropRecordType`] (which takes its child tables with it),
    /// the child table of a removed table field by [`DataLoss::DropField`]. Both name the record
    /// type and field as the old schema has them.
    fn drop_tables(
        &self,
        new: &Schema,
        (uses, plan): (&mut OptionUse<'_>, &mut Plan),
    ) -> Result<(), MetaError> {
        for old_table in self.old {
            if self.new.iter().any(|new_table| self.same_table(old_table, new_table)) {
                continue;
            }
            let record_type = old_table.owner.name.clone();
            let owner_stays = new.get(self.renames.record_type_to(&record_type)).is_some();
            match &old_table.child_of {
                None => uses.require_allowed(DataLoss::DropRecordType { record_type })?,
                Some((_, field)) if owner_stays => {
                    uses.require_allowed(DataLoss::DropField {
                        record_type,
                        field: field.name.clone(),
                    })?;
                }
                // The child table of a record type that goes: its DropRecordType covers it.
                Some(_) => {}
            }
            plan.dropped_tables.push(old_table.name.clone());
        }
        Ok(())
    }
}
