// SPDX-License-Identifier: AGPL-3.0-only
//! The text of every query that reads records. Identifiers come only from the [`Shape`] (checked
//! `SqlIdent`s), the rest is fixed text, and every value is a numbered parameter.
//!
//! A record is read in the shape it travels: a link column becomes the target's name through a
//! subquery within the same tenant, money its decimal text (`::text` of the `bigint`), and a
//! date `YYYY-MM-DD` (`to_char`, whatever the session's `DateStyle`). After the columns come the
//! link columns' ids as stored, in column order, for the record's `_links` (`decode`). Every
//! statement names the tenant.

use erpcraft_meta::SqlIdent;

use crate::shape::{ChildTable, Column, ColumnKind, Shape};
use crate::version::version_expr;

/// The alias of the record's table.
pub(super) const RECORD: &str = "r";

/// The alias of a child table.
const ROW: &str = "c";

/// The expression reading `column` of the row aliased `alias`, as it travels.
pub(super) fn column_expr(column: &Column<'_>, alias: &str) -> String {
    let value = format!("{alias}.{}", column.ident.quoted());
    match &column.kind {
        ColumnKind::Text | ColumnKind::Int | ColumnKind::Bool => value,
        ColumnKind::Money => format!("{value}::text"),
        ColumnKind::Date => format!("to_char({value}, 'YYYY-MM-DD')"),
        ColumnKind::Link(target) => format!(
            "(SELECT l.\"name\" FROM {} AS l WHERE l.\"tenant_id\" = {alias}.\"tenant_id\" \
             AND l.\"id\" = {value})",
            target.quoted()
        ),
    }
}

/// Every column of `columns` as it travels, then the stored id of each link column, all of the
/// row aliased `alias`.
fn column_items(columns: &[Column<'_>], alias: &str) -> Vec<String> {
    let mut items: Vec<String> = columns.iter().map(|column| column_expr(column, alias)).collect();
    items.extend(
        columns
            .iter()
            .filter(|column| matches!(column.kind, ColumnKind::Link(_)))
            .map(|column| format!("{alias}.{}", column.ident.quoted())),
    );
    items
}

/// What a record's query selects: `id` and `name` for a standalone record type, then every
/// column in the shape's order and its link columns' ids ([`column_items`]).
fn record_items(shape: &Shape<'_>) -> Vec<String> {
    let mut items = Vec::new();
    if !shape.is_single() {
        items.push(format!("{RECORD}.\"id\""));
        items.push(format!("{RECORD}.\"name\""));
    }
    items.extend(column_items(&shape.columns, RECORD));
    items
}

/// [`record_items`] joined, for a list's page.
fn record_list(shape: &Shape<'_>) -> String {
    record_items(shape).join(", ")
}

/// [`record_items`] and, last, the row's version (`crate::version`), for one record read with
/// its version in the same statement.
fn versioned_list(shape: &Shape<'_>) -> String {
    let mut items = record_items(shape);
    items.push(version_expr(RECORD));
    items.join(", ")
}

/// One standalone record and, after its columns, its version: `$1` the tenant, `$2` the id.
pub(crate) fn select_by_id(shape: &Shape<'_>) -> String {
    format!(
        "SELECT {} FROM {} AS {RECORD} WHERE {RECORD}.\"tenant_id\" = $1 AND {RECORD}.\"id\" = $2",
        versioned_list(shape),
        shape.table.quoted()
    )
}

/// A single record type's record and, after its columns, its version: `$1` the tenant.
pub(crate) fn select_single(shape: &Shape<'_>) -> String {
    format!(
        "SELECT {} FROM {} AS {RECORD} WHERE {RECORD}.\"tenant_id\" = $1",
        versioned_list(shape),
        shape.table.quoted()
    )
}

/// Where a page of a list starts and how long it is, as parameter numbers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageParams {
    /// The parameter holding the last id of the page before, if there was one.
    pub(crate) after: Option<usize>,
    /// The parameter holding how many rows to fetch.
    pub(crate) limit: usize,
}

/// One page of a list, in id order: the permission `filter` (which names the tenant, with
/// unqualified columns of the record's table), then the rows after the cursor.
pub(crate) fn select_page(shape: &Shape<'_>, filter: &str, params: PageParams) -> String {
    let after =
        params.after.map(|param| format!(" AND {RECORD}.\"id\" > ${param}")).unwrap_or_default();
    format!(
        "SELECT {} FROM {} AS {RECORD} WHERE {filter}{after} ORDER BY {RECORD}.\"id\" LIMIT ${}",
        record_list(shape),
        shape.table.quoted(),
        params.limit
    )
}

/// The rows of table field `child` of the parents in `$2` (a `bigint[]`) of tenant `$1`: the
/// parent's id first, then every column and the link columns' ids, in parent and `idx` order.
pub(crate) fn select_rows(child: &ChildTable<'_>) -> String {
    let mut items = vec![format!("{ROW}.\"parent\"")];
    items.extend(column_items(&child.columns, ROW));
    format!(
        "SELECT {} FROM {} AS {ROW} WHERE {ROW}.\"tenant_id\" = $1 AND {ROW}.\"parent\" = ANY($2) \
         ORDER BY {ROW}.\"parent\", {ROW}.\"idx\"",
        items.join(", "),
        child.table.quoted()
    )
}

/// The id of the record of `table` named `$2` in tenant `$1`.
pub(crate) fn select_id_by_name(table: &SqlIdent) -> String {
    format!("SELECT \"id\" FROM {} WHERE \"tenant_id\" = $1 AND \"name\" = $2", table.quoted())
}

/// The name of the record of `table` with id `$2` in tenant `$1`.
pub(crate) fn select_name_by_id(table: &SqlIdent) -> String {
    format!("SELECT \"name\" FROM {} WHERE \"tenant_id\" = $1 AND \"id\" = $2", table.quoted())
}

/// Locks the record about to change (`$1` the tenant, `$2` the id; the tenant alone for a single
/// record type) until the transaction ends, so two changes of one record run one after the
/// other and each audits what it really replaced.
pub(crate) fn lock_record(shape: &Shape<'_>) -> String {
    let key = if shape.is_single() { "" } else { " AND \"id\" = $2" };
    format!(
        "SELECT 1 FROM {} WHERE \"tenant_id\" = $1{key} FOR NO KEY UPDATE",
        shape.table.quoted()
    )
}

/// A single record type's link ids (`$1` the tenant), in the order of its link columns, after a
/// constant so the row is there even with no link.
pub(crate) fn select_single_links(shape: &Shape<'_>) -> String {
    let mut items = vec!["1".to_owned()];
    items.extend(
        shape
            .columns
            .iter()
            .filter(|column| matches!(column.kind, ColumnKind::Link(_)))
            .map(|column| column.ident.quoted()),
    );
    format!("SELECT {} FROM {} WHERE \"tenant_id\" = $1", items.join(", "), shape.table.quoted())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::tests::sample_schema;

    #[test]
    fn a_record_is_read_with_links_as_names_money_as_text_and_dates_as_iso() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let sql = select_by_id(&shape);
        assert!(sql.starts_with("SELECT r.\"id\", r.\"name\", r.\"code\", "), "{sql}");
        assert!(sql.contains(
            "(SELECT l.\"name\" FROM \"party\" AS l WHERE l.\"tenant_id\" = r.\"tenant_id\" \
             AND l.\"id\" = r.\"party\")"
        ));
        assert!(sql.contains("r.\"total\"::text"));
        assert!(sql.contains("to_char(r.\"due\", 'YYYY-MM-DD')"));
        // The link columns' ids follow the columns, before the version.
        let link_ids = "r.\"notes\", r.\"seen\", r.\"party\", r.\"currency\", (extract";
        assert!(sql.contains(link_ids), "{sql}");
        assert!(sql.ends_with(
            ", (extract(epoch FROM r.\"modified_at\") * 1000000)::bigint \
             FROM \"order\" AS r WHERE r.\"tenant_id\" = $1 AND r.\"id\" = $2"
        ));
    }

    #[test]
    fn a_single_record_has_no_id_or_name_and_is_found_by_its_tenant() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "settings").unwrap();
        assert_eq!(
            select_single(&shape),
            "SELECT (SELECT l.\"name\" FROM \"party\" AS l WHERE l.\"tenant_id\" = \
             r.\"tenant_id\" AND l.\"id\" = r.\"home\"), r.\"home\", \
             (extract(epoch FROM r.\"modified_at\") * 1000000)::bigint FROM \"settings\" AS r \
             WHERE r.\"tenant_id\" = $1"
        );
        assert_eq!(
            select_single_links(&shape),
            "SELECT 1, \"home\" FROM \"settings\" WHERE \"tenant_id\" = $1"
        );
        assert_eq!(
            lock_record(&shape),
            "SELECT 1 FROM \"settings\" WHERE \"tenant_id\" = $1 FOR NO KEY UPDATE"
        );
    }

    #[test]
    fn a_linked_records_name_is_found_by_its_id_within_the_tenant() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "party").unwrap();
        assert_eq!(
            select_name_by_id(&shape.table),
            "SELECT \"name\" FROM \"party\" WHERE \"tenant_id\" = $1 AND \"id\" = $2"
        );
    }

    #[test]
    fn a_page_follows_the_filter_with_the_cursor_and_the_limit() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "party").unwrap();
        let filter = "(\"tenant_id\" = $1)";
        let first = select_page(&shape, filter, PageParams { after: None, limit: 2 });
        assert_eq!(
            first,
            "SELECT r.\"id\", r.\"name\", r.\"party_name\" FROM \"party\" AS r \
             WHERE (\"tenant_id\" = $1) ORDER BY r.\"id\" LIMIT $2"
        );
        let next = select_page(&shape, filter, PageParams { after: Some(2), limit: 3 });
        assert!(next.contains("WHERE (\"tenant_id\" = $1) AND r.\"id\" > $2 ORDER BY"), "{next}");
        assert!(next.ends_with("LIMIT $3"));
    }

    #[test]
    fn child_rows_come_in_parent_and_idx_order() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let sql = select_rows(shape.children.first().unwrap());
        assert!(sql.starts_with("SELECT c.\"parent\", (SELECT l.\"name\" FROM \"party\""), "{sql}");
        assert!(sql.contains("c.\"qty\", c.\"party\" FROM"), "{sql}");
        assert!(sql.ends_with(
            "FROM \"order__lines\" AS c WHERE c.\"tenant_id\" = $1 AND c.\"parent\" = ANY($2) \
             ORDER BY c.\"parent\", c.\"idx\""
        ));
    }
}
