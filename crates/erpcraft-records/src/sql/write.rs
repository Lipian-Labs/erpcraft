// SPDX-License-Identifier: AGPL-3.0-only
//! The text of every statement that writes records. Identifiers come only from the [`Shape`],
//! every value is a numbered parameter, and every statement names the tenant (`$1`). A date
//! parameter is cast in the statement (`$n::date`). Read-only columns are never written: a body
//! cannot set them, so the database's own value stays.

use crate::shape::{ChildTable, Column, ColumnKind, Shape};
use crate::version::version_expr;

/// The parameters every insert and update starts with: the tenant and the id (or name).
const LEADING_PARAMS: usize = 2;

/// The first parameter of a child row's values: after the tenant, the parent and `idx`.
const FIRST_ROW_PARAM: usize = 4;

/// Parameter `number` for a value of `column`.
fn placeholder(column: &Column<'_>, number: usize) -> String {
    if matches!(column.kind, ColumnKind::Date) {
        format!("${number}::date")
    } else {
        format!("${number}")
    }
}

/// How a new record's name is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameValue {
    /// Bound as parameter `$2`.
    Bound,
    /// Made by the database: a random UUID.
    Random,
}

/// Inserts a standalone record: `$1` the tenant, then the name (`$2` when bound), then the
/// values of `columns` in order. Returns the new id and name.
pub(crate) fn insert_record(shape: &Shape<'_>, columns: &[&Column<'_>], name: NameValue) -> String {
    let (name_value, first) = match name {
        NameValue::Bound => ("$2", LEADING_PARAMS.saturating_add(1)),
        NameValue::Random => ("gen_random_uuid()::text", LEADING_PARAMS),
    };
    let mut names = vec!["\"tenant_id\"".to_owned(), "\"name\"".to_owned()];
    let mut values = vec!["$1".to_owned(), name_value.to_owned()];
    for (number, column) in (first..).zip(columns) {
        names.push(column.ident.quoted());
        values.push(placeholder(column, number));
    }
    format!(
        "INSERT INTO {} ({}) VALUES ({}) RETURNING \"id\", \"name\"",
        shape.table.quoted(),
        names.join(", "),
        values.join(", ")
    )
}

/// What an update sets besides `modified_at`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Changes<'c, 's> {
    /// The columns whose values changed, bound in this order.
    pub(crate) columns: &'c [&'c Column<'s>],
    /// Whether the name changed, bound after the columns.
    pub(crate) rename: bool,
}

/// What an update sets `modified_at` to: the later of the transaction's time and the old value
/// plus one microsecond. The update holds the row's lock, so the record's version
/// (`crate::version`) strictly increases on every update, two in one transaction included.
const NEXT_MODIFIED_AT: &str =
    "\"modified_at\" = greatest(now(), \"modified_at\" + interval '1 microsecond')";

/// Updates a record: `$1` the tenant, `$2` the id (none for a single record type), then the
/// values of the changed columns, then the new name; `modified_at` moves on
/// ([`NEXT_MODIFIED_AT`]).
pub(crate) fn update_record(shape: &Shape<'_>, changes: Changes<'_, '_>) -> String {
    let (key, first) = if shape.is_single() {
        ("", LEADING_PARAMS)
    } else {
        (" AND \"id\" = $2", LEADING_PARAMS.saturating_add(1))
    };
    let mut numbers = first..;
    let mut sets: Vec<String> = changes
        .columns
        .iter()
        .zip(numbers.by_ref())
        .map(|(column, number)| {
            format!("{} = {}", column.ident.quoted(), placeholder(column, number))
        })
        .collect();
    if changes.rename {
        sets.push(format!("\"name\" = ${}", numbers.next().unwrap_or_default()));
    }
    sets.push(NEXT_MODIFIED_AT.to_owned());
    format!("UPDATE {} SET {} WHERE \"tenant_id\" = $1{key}", shape.table.quoted(), sets.join(", "))
}

/// Whether a delete deletes the row only while it has a given version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeleteIf {
    /// Whatever its version.
    Any,
    /// Only while its version (`crate::version`) is `$3`.
    Version,
}

/// Deletes a standalone record: `$1` the tenant, `$2` the id, and with [`DeleteIf::Version`]
/// only while its version is `$3`. Its child rows go with it (`ON DELETE CASCADE`).
pub(crate) fn delete_record(shape: &Shape<'_>, condition: DeleteIf) -> String {
    let version = match condition {
        DeleteIf::Any => String::new(),
        DeleteIf::Version => format!(" AND {} = $3", version_expr("")),
    };
    format!(
        "DELETE FROM {} WHERE \"tenant_id\" = $1 AND \"id\" = $2{version}",
        shape.table.quoted()
    )
}

/// Deletes every row of table field `child` of parent `$2` in tenant `$1`.
pub(crate) fn delete_rows(child: &ChildTable<'_>) -> String {
    format!("DELETE FROM {} WHERE \"tenant_id\" = $1 AND \"parent\" = $2", child.table.quoted())
}

/// Inserts one row of table field `child`: `$1` the tenant, `$2` the parent, `$3` its `idx`,
/// then the values of its writable columns in order.
pub(crate) fn insert_row(child: &ChildTable<'_>) -> String {
    let mut names = vec!["\"tenant_id\"".to_owned(), "\"parent\"".to_owned(), "\"idx\"".to_owned()];
    let mut values = vec!["$1".to_owned(), "$2".to_owned(), "$3".to_owned()];
    let writable = child.columns.iter().filter(|column| !column.field.read_only);
    for (number, column) in (FIRST_ROW_PARAM..).zip(writable) {
        names.push(column.ident.quoted());
        values.push(placeholder(column, number));
    }
    format!(
        "INSERT INTO {} ({}) VALUES ({})",
        child.table.quoted(),
        names.join(", "),
        values.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::tests::sample_schema;

    #[test]
    fn an_insert_binds_the_tenant_the_name_and_each_value() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let wanted = ["code", "due"];
        let columns: Vec<&Column<'_>> =
            shape.columns.iter().filter(|c| wanted.contains(&c.ident.as_str())).collect();
        assert_eq!(
            insert_record(&shape, &columns, NameValue::Bound),
            "INSERT INTO \"order\" (\"tenant_id\", \"name\", \"code\", \"due\") \
             VALUES ($1, $2, $3, $4::date) RETURNING \"id\", \"name\""
        );
        assert_eq!(
            insert_record(&shape, &columns, NameValue::Random),
            "INSERT INTO \"order\" (\"tenant_id\", \"name\", \"code\", \"due\") \
             VALUES ($1, gen_random_uuid()::text, $2, $3::date) RETURNING \"id\", \"name\""
        );
    }

    #[test]
    fn an_update_sets_only_what_changed_and_moves_the_time_on() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let code = shape.columns.first().unwrap();
        let changes = Changes { columns: &[code], rename: true };
        assert_eq!(
            update_record(&shape, changes),
            "UPDATE \"order\" SET \"code\" = $3, \"name\" = $4, \
             \"modified_at\" = greatest(now(), \"modified_at\" + interval '1 microsecond') \
             WHERE \"tenant_id\" = $1 AND \"id\" = $2"
        );
        let single = Shape::of(&schema, "settings").unwrap();
        let home = single.columns.first().unwrap();
        assert_eq!(
            update_record(&single, Changes { columns: &[home], rename: false }),
            "UPDATE \"settings\" SET \"home\" = $2, \
             \"modified_at\" = greatest(now(), \"modified_at\" + interval '1 microsecond') \
             WHERE \"tenant_id\" = $1"
        );
        // A change of child rows alone still moves the parent's time on.
        assert_eq!(
            update_record(&shape, Changes { columns: &[], rename: false }),
            "UPDATE \"order\" SET \
             \"modified_at\" = greatest(now(), \"modified_at\" + interval '1 microsecond') \
             WHERE \"tenant_id\" = $1 AND \"id\" = $2"
        );
    }

    #[test]
    fn a_delete_may_be_bound_to_the_version() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        assert_eq!(
            delete_record(&shape, DeleteIf::Any),
            "DELETE FROM \"order\" WHERE \"tenant_id\" = $1 AND \"id\" = $2"
        );
        assert_eq!(
            delete_record(&shape, DeleteIf::Version),
            "DELETE FROM \"order\" WHERE \"tenant_id\" = $1 AND \"id\" = $2 \
             AND (extract(epoch FROM \"modified_at\") * 1000000)::bigint = $3"
        );
    }

    #[test]
    fn child_rows_are_written_with_their_parent_and_position() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let child = shape.children.first().unwrap();
        assert_eq!(
            insert_row(child),
            "INSERT INTO \"order__lines\" (\"tenant_id\", \"parent\", \"idx\", \"party\", \"qty\") \
             VALUES ($1, $2, $3, $4, $5)"
        );
        assert_eq!(
            delete_rows(child),
            "DELETE FROM \"order__lines\" WHERE \"tenant_id\" = $1 AND \"parent\" = $2"
        );
    }
}
