// SPDX-License-Identifier: AGPL-3.0-only
//! List: one page in id order after the cursor, limited in SQL to the rows the user may read
//! (`erpcraft_permissions::list_filter`, which also names the tenant), one row more than the
//! page fetched to know whether more follow, then the page's child rows.

use erpcraft_api::{MAX_LIMIT, Record};
use erpcraft_meta::Schema;
use erpcraft_permissions::{ListFilter, list_filter};
use sqlx::{AssertSqlSafe, PgConnection};

use crate::cursor;
use crate::error::RecordError;
use crate::policy::{Operation, check_allowed};
use crate::scope::{Page, PageRequest, Scope};
use crate::shape::Shape;
use crate::sql::{PageParams, read_record, select_page};
use crate::store::attach_rows;

/// The permission filter's first parameter: it comes first in the query.
const FIRST_PARAM: usize = 1;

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
    let after = page.cursor.map(cursor::decode).transpose()?;
    let filter =
        list_filter(conn, schema, (scope.principal, scope.record_type, FIRST_PARAM)).await?;
    let rows = fetch(conn, &shape, (filter, after, page.limit)).await?;
    let (mut records, next_cursor) = split(rows, page.limit);
    attach_rows(conn, &shape, (scope.principal.tenant_id.0, &mut records)).await?;
    let records = records.into_iter().map(|(_, record)| record).collect();
    Ok(Page { records, next_cursor })
}

/// Up to `limit + 1` records the filter lets through, after the id `after`, in id order.
async fn fetch(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (filter, after, limit): (ListFilter, Option<i64>, u32),
) -> Result<Vec<(i64, Record)>, RecordError> {
    let next = filter.param_count().saturating_add(FIRST_PARAM);
    let params = match after {
        Some(_) => PageParams { after: Some(next), limit: next.saturating_add(1) },
        None => PageParams { after: None, limit: next },
    };
    let sql = select_page(shape, filter.sql(), params);
    let mut query = filter.bind_to(sqlx::query(AssertSqlSafe(sql)));
    if let Some(after) = after {
        query = query.bind(after);
    }
    let rows = query.bind(i64::from(limit.saturating_add(1))).fetch_all(&mut *conn).await?;
    let mut records = Vec::new();
    for row in &rows {
        records.push(read_record(row, &shape.columns)?);
    }
    Ok(records)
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
}
