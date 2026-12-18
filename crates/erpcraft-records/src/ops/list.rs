// SPDX-License-Identifier: AGPL-3.0-only
//! List: one page in id order after the cursor, limited in SQL to the rows the user may read
//! (`erpcraft_permissions::list_filter`, which also names the tenant) and, after it, to the rows
//! that meet the list's field filters (checked first, before anything is read), one row more
//! than the page fetched to know whether more follow, then the page's child rows.
//!
//! The filters only narrow the permission's condition (`AND`), so a filtered list never holds a
//! row the unfiltered one would not. The cursor is the last id of the page before, whatever the
//! filters: with the same filters the next page follows; with others, the list goes on after
//! that id with the new ones.

use erpcraft_api::{MAX_LIMIT, Record};
use erpcraft_meta::Schema;
use erpcraft_permissions::{ListFilter, list_filter};
use sqlx::{AssertSqlSafe, PgConnection};

use crate::cursor;
use crate::error::RecordError;
use crate::filter::Filterable;
use crate::policy::{Operation, check_allowed};
use crate::scope::{Page, PageRequest, Scope};
use crate::shape::Shape;
use crate::sql::{
    FieldConditions, PageParams, bind_filters, field_conditions, read_record, select_page,
};
use crate::store::attach_rows;

/// The permission filter's first parameter: it comes first in the query.
const FIRST_PARAM: usize = 1;

/// What one page's query asks for.
struct Wanted {
    /// The rows the user may read; its parameters come first.
    permission: ListFilter,
    /// The rows that meet the field filters; their parameters come next.
    fields: FieldConditions,
    /// The last id of the page before, if any.
    after: Option<i64>,
    /// The page's size.
    limit: u32,
}

/// One page of `scope.record_type`.
///
/// # Errors
/// As `Records::list`.
pub(crate) async fn list(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, page): (Scope<'_>, PageRequest<'_>),
) -> Result<Page, RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_allowed(&shape, Operation::List)?;
    if page.limit == 0 || page.limit > MAX_LIMIT {
        return Err(RecordError::InvalidLimit(page.limit));
    }
    let filters =
        Filterable::of(shape.record_type).check(page.filters).map_err(RecordError::BadFilter)?;
    let after = page.cursor.map(cursor::decode).transpose()?;
    let permission =
        list_filter(conn, schema, (scope.principal, scope.record_type, FIRST_PARAM)).await?;
    let first_field_param = permission.param_count().saturating_add(FIRST_PARAM);
    let fields = field_conditions(&shape, &filters, first_field_param)?;
    let wanted = Wanted { permission, fields, after, limit: page.limit };
    let rows = fetch(conn, &shape, wanted).await?;
    let (mut records, next_cursor) = split(rows, page.limit);
    attach_rows(conn, &shape, (scope.principal.tenant_id.0, &mut records)).await?;
    let records = records.into_iter().map(|(_, record)| record).collect();
    Ok(Page { records, next_cursor })
}

/// Up to `limit + 1` records the conditions let through, after the id `after`, in id order.
async fn fetch(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    wanted: Wanted,
) -> Result<Vec<(i64, Record)>, RecordError> {
    let next = wanted
        .permission
        .param_count()
        .saturating_add(FIRST_PARAM)
        .saturating_add(wanted.fields.params.len());
    let params = match wanted.after {
        Some(_) => PageParams { after: Some(next), limit: next.saturating_add(1) },
        None => PageParams { after: None, limit: next },
    };
    let condition = where_condition(wanted.permission.sql(), &wanted.fields.sql);
    let sql = select_page(shape, &condition, params);
    let query = wanted.permission.bind_to(sqlx::query(AssertSqlSafe(sql)));
    let mut query = bind_filters(query, wanted.fields.params);
    if let Some(after) = wanted.after {
        query = query.bind(after);
    }
    let limit = i64::from(wanted.limit.saturating_add(1));
    let rows = query.bind(limit).fetch_all(&mut *conn).await?;
    let mut records = Vec::new();
    for row in &rows {
        records.push(read_record(row, &shape.columns)?);
    }
    Ok(records)
}

/// The permission's condition and, after it, each field condition, all of which must hold.
fn where_condition(permission: &str, fields: &[String]) -> String {
    let mut parts = vec![permission.to_owned()];
    parts.extend(fields.iter().map(|condition| format!("({condition})")));
    parts.join(" AND ")
}

/// The page's records and, when a record past the page was fetched, the next page's cursor.
fn split(mut rows: Vec<(i64, Record)>, limit: u32) -> (Vec<(i64, Record)>, Option<String>) {
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    if rows.len() <= limit {
        return (rows, None);
    }
    rows.truncate(limit);
    let next = rows.last().map(|(id, _)| cursor::encode(*id));
    (rows, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(ids: &[i64]) -> Vec<(i64, Record)> {
        ids.iter().map(|id| (*id, Record::new())).collect()
    }

    #[test]
    fn a_page_with_one_row_more_has_a_next_cursor_after_its_last_record() {
        let (page, next) = split(rows(&[3, 5, 9]), 2);
        assert_eq!(page.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [3, 5]);
        assert_eq!(next.as_deref(), Some("i5"));
    }

    #[test]
    fn a_page_without_more_rows_has_none() {
        let (page, next) = split(rows(&[3, 5]), 2);
        assert_eq!(page.len(), 2);
        assert_eq!(next, None);
    }

    #[test]
    fn the_field_conditions_narrow_the_permissions() {
        let permission = "(\"tenant_id\" = $1)";
        assert_eq!(where_condition(permission, &[]), permission);
        let fields = ["r.\"abbr\" = $2".to_owned(), "r.\"tax_id\" IS NULL".to_owned()];
        assert_eq!(
            where_condition(permission, &fields),
            "(\"tenant_id\" = $1) AND (r.\"abbr\" = $2) AND (r.\"tax_id\" IS NULL)"
        );
    }
}
