// SPDX-License-Identifier: AGPL-3.0-only
//! [`user_activity`]: what one user did, their audit rows across every record, newest first, a
//! page at a time, for a reader allowed to see that user and only the rows of records the reader
//! may read now.
//!
//! - **Who may ask.** The user themself, or a reader who may read that user's User record
//!   (`erpcraft_permissions::authorize` with read on it by id, the check that guards reading the
//!   record): a System Manager by the standard rules. Anyone else is refused as `history` refuses
//!   a record they may not read, so a refusal and a user who does not exist look alike. The
//!   user themself needs no right on their User record, but must still exist in the tenant: a
//!   session that outlived its user reads as a missing user.
//! - **Which rows.** A row is shown only if the reader may read its record now, by the decision
//!   `history` makes for that record (`sight.rs`): one user's activity never tells a reader of a
//!   record whose history they could not read. Rows of a record that is gone (deleted since) are
//!   left out, as `history` cannot read a deleted record's history yet (#26). Each shown row then
//!   has the link values the reader's user permissions refuse hidden, as in `history` (`hide.rs`).
//! - **Paging that says little of what was left out.** Rows are scanned newest first in batches
//!   until the page is full, so a page holds [`Page::limit`] rows whenever the scan finds that
//!   many shown rows, however many were left out between them; the cursor
//!   ([`ActivityPage::next`]) is the last shown row's id. A scan stops after [`MAX_SCANNED_ROWS`]
//!   rows, so a reader who may see few of a busy user's rows cannot make one request read the
//!   whole log: such a page can come back short with a cursor (the last row scanned). Row ids
//!   are numbered across the whole table, every user and tenant, so the gaps between shown ids
//!   say nothing.
//! - **A page is full only within the bound.** A short page, even an empty one, can have a
//!   cursor; only `next` being `None` says no older row is left. At the bound the cursor is the
//!   last row scanned, which the reader may not see, and an empty page with a cursor tells them
//!   that exactly [`MAX_SCANNED_ROWS`] rows they may not see came before it. That much is shown
//!   on purpose: hiding it would need a cursor the reader cannot read, so a secret kept across
//!   restarts (the id encrypted with a stored key); a hash cannot be turned back into a row id.
//! - **A cursor belongs to its user.** It must name a row of the user asked about in the
//!   reader's tenant ([`AuditLogError::InvalidCursor`] otherwise), checked after the reader is
//!   let see that user, so a cursor never lets a reader page through anyone else's rows.
//! - Rows are read by tenant and user id; the index `audit_log_user_activity` (tenant, user, id)
//!   finds a page of a user's rows, ordered by id as `history` orders a record's.
//! - As `history`, run it in one transaction at `REPEATABLE READ` or stricter (the server's
//!   read-only transaction is), so the user check, the row decisions and the hiding see one
//!   snapshot.

use std::collections::BTreeMap;

use erpcraft_auth::{Principal, UserId};
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{PermissionError, RecordKey, Request, Subject, authorize};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::error::AuditLogError;
use crate::hide::hide_links_of;
use crate::read::{HistoryEntry, MAX_LIMIT, Page, checked_limit, entry_from_row};
use crate::sight::{RowRecord, Sight};
use crate::write::AuditId;

/// The record type of the users whose activity is read, by its name in the schema.
pub const USER_RECORD_TYPE: &str = "user";

/// The most audit rows one request reads looking for rows its reader may see.
pub const MAX_SCANNED_ROWS: usize = 1000;

/// Rows read per query of the scan.
const SCAN_BATCH: u16 = MAX_LIMIT;

/// Whose activity to read, for whom.
#[derive(Debug, Clone, Copy)]
pub struct ActivityRequest {
    /// Who asks.
    pub principal: Principal,
    /// The user whose rows are read, in the principal's tenant.
    pub user: UserId,
    /// Which rows.
    pub page: Page,
}

/// One row of a user's activity: the record it is about and the row as a history shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityEntry {
    /// The record's record type, by name.
    pub record_type: String,
    /// The record's id (a single record type's rows carry the tenant's id).
    pub record_id: i64,
    /// The row, with the link values the reader may not see hidden.
    pub entry: HistoryEntry,
}

/// One page of a user's activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityPage {
    /// The rows, newest first.
    pub entries: Vec<ActivityEntry>,
    /// Where the next page starts ([`Page::before`]), or `None` when no older row of the user
    /// is left to look at.
    pub next: Option<AuditId>,
}

/// A user's rows, newest first: the columns of `history`'s query, then the record.
const SELECT_BY_USER: &str = "SELECT id, record_name::text, operation::text, user_id, \
            system_actor::text, (extract(epoch FROM recorded_at) * 1000000)::bigint, \
            changes::text, agent_key_id, record_type::text, record_id \
       FROM audit_log \
      WHERE tenant_id = $1 AND user_id = $2 \
        AND ($3::bigint IS NULL OR id < $3) \
      ORDER BY id DESC \
      LIMIT $4";

/// Whether the tenant has the user.
const USER_EXISTS: &str =
    "SELECT EXISTS (SELECT 1 FROM \"user\" WHERE tenant_id = $1 AND id = $2)";

/// Whether a row id is one of the user's rows in the tenant.
const IS_USERS_ROW: &str = "SELECT EXISTS (SELECT 1 FROM audit_log \
      WHERE tenant_id = $1 AND user_id = $2 AND id = $3)";

/// The column of a row's record type in [`SELECT_BY_USER`], after `history`'s columns.
const RECORD_TYPE_COLUMN: usize = 8;

/// The column of a row's record id in [`SELECT_BY_USER`].
const RECORD_ID_COLUMN: usize = 9;

/// One page of the rows `request.user` wrote, newest first, if `request.principal` is that user
/// or may read their User record; only the rows of records the principal may read now, with the
/// link values their user permissions refuse hidden.
///
/// # Errors
/// [`AuditLogError::InvalidLimit`] for a page of no rows or more than [`MAX_LIMIT`];
/// [`AuditLogError::Permission`] if the principal may not read the user or the tenant has no
/// such user; [`AuditLogError::InvalidCursor`] if [`Page::before`] is not a row of that user;
/// [`AuditLogError::Corrupt`] or [`AuditLogError::Json`] for a stored row the table's rules
/// should have kept out; or [`AuditLogError::Database`].
pub async fn user_activity(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &ActivityRequest,
) -> Result<ActivityPage, AuditLogError> {
    checked_limit(request.page.limit)?;
    may_see_user(conn, schema, request).await?;
    check_cursor(conn, request).await?;
    let found = scan(conn, schema, request).await?;
    let (shown, next) = found.finish(usize::from(request.page.limit));
    let entries = hide_by_record_type(conn, schema, (request.principal, shown)).await?;
    Ok(ActivityPage { entries, next })
}

/// Refuses unless the principal is the user asked about, still in the tenant, or may read their
/// User record (which also finds a missing user missing).
async fn may_see_user(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &ActivityRequest,
) -> Result<(), AuditLogError> {
    if request.user == request.principal.user_id {
        return user_exists(conn, request).await;
    }
    let ask = Request {
        principal: request.principal,
        record_type: USER_RECORD_TYPE,
        operation: PermissionType::Read,
        subject: Subject::Stored(RecordKey::Id(request.user.0)),
    };
    authorize(conn, schema, &ask).await?;
    Ok(())
}

/// Refuses as a missing user unless the principal's tenant has `request.user`.
async fn user_exists(
    conn: &mut PgConnection,
    request: &ActivityRequest,
) -> Result<(), AuditLogError> {
    let exists: bool = sqlx::query_scalar(USER_EXISTS)
        .bind(request.principal.tenant_id.0)
        .bind(request.user.0)
        .fetch_one(&mut *conn)
        .await?;
    if exists { Ok(()) } else { Err(PermissionError::NotFound.into()) }
}

/// Refuses a cursor that is not a row of `request.user` in the principal's tenant: rows are never
/// deleted, so every cursor a page of this user gave still is one.
async fn check_cursor(
    conn: &mut PgConnection,
    request: &ActivityRequest,
) -> Result<(), AuditLogError> {
    let Some(before) = request.page.before else { return Ok(()) };
    let is_users: bool = sqlx::query_scalar(IS_USERS_ROW)
        .bind(request.principal.tenant_id.0)
        .bind(request.user.0)
        .bind(before.0)
        .fetch_one(&mut *conn)
        .await?;
    if is_users { Ok(()) } else { Err(AuditLogError::InvalidCursor) }
}

/// What a scan gathered.
#[derive(Debug, Default)]
struct Scan {
    /// The rows the reader may see, newest first.
    shown: Vec<ActivityEntry>,
    /// How many rows were read.
    scanned: usize,
    /// The oldest row read.
    last_scanned: Option<AuditId>,
    /// `true` once no older row is left.
    exhausted: bool,
}

impl Scan {
    /// `true` when the scan may stop: one shown row more than a page (so another page follows),
    /// no older row, or the most rows a request reads.
    fn is_done(&self, limit: usize) -> bool {
        self.shown.len() > limit || self.exhausted || self.scanned >= MAX_SCANNED_ROWS
    }

    /// The page of at most `limit` rows and where the next starts: after the last shown row when
    /// more shown rows follow, nowhere when no row is left, or after the last row read when the
    /// scan stopped at its bound.
    fn finish(mut self, limit: usize) -> (Vec<ActivityEntry>, Option<AuditId>) {
        if self.shown.len() > limit {
            self.shown.truncate(limit);
            let next = self.shown.last().map(|row| row.entry.id);
            return (self.shown, next);
        }
        let next = if self.exhausted { None } else { self.last_scanned };
        (self.shown, next)
    }
}

/// Reads `request.user`'s rows older than the page's cursor, batch by batch, keeping those the
/// principal may see, until [`Scan::is_done`].
async fn scan(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &ActivityRequest,
) -> Result<Scan, AuditLogError> {
    let limit = usize::from(request.page.limit);
    let mut sight = Sight::new(schema, request.principal);
    let mut scan = Scan::default();
    let mut before = request.page.before;
    while !scan.is_done(limit) {
        let batch = read_batch(conn, (request, before)).await?;
        scan.exhausted = batch.len() < usize::from(SCAN_BATCH);
        scan.scanned = scan.scanned.saturating_add(batch.len());
        if let Some(last) = batch.last() {
            scan.last_scanned = Some(last.entry.id);
            before = Some(last.entry.id);
        }
        let records: Vec<RowRecord> =
            batch.iter().map(|row| (row.record_type.clone(), row.record_id)).collect();
        let seen = sight.decide(conn, &records).await?;
        let kept = batch.into_iter().zip(seen).filter_map(|(row, shown)| shown.then_some(row));
        scan.shown.extend(kept);
    }
    Ok(scan)
}

/// One batch of `request.user`'s rows older than `before`, newest first.
async fn read_batch(
    conn: &mut PgConnection,
    (request, before): (&ActivityRequest, Option<AuditId>),
) -> Result<Vec<ActivityEntry>, AuditLogError> {
    let rows = sqlx::query(SELECT_BY_USER)
        .bind(request.principal.tenant_id.0)
        .bind(request.user.0)
        .bind(before.map(|id| id.0))
        .bind(i64::from(SCAN_BATCH))
        .fetch_all(&mut *conn)
        .await?;
    rows.iter().map(activity_from_row).collect()
}

/// One row of [`SELECT_BY_USER`] as an [`ActivityEntry`].
fn activity_from_row(row: &PgRow) -> Result<ActivityEntry, AuditLogError> {
    Ok(ActivityEntry {
        record_type: row.try_get(RECORD_TYPE_COLUMN)?,
        record_id: row.try_get(RECORD_ID_COLUMN)?,
        entry: entry_from_row(row)?,
    })
}

/// One row of a record type's group: where it stood in the page and its record's id, then the row.
type PlacedEntry = ((usize, i64), HistoryEntry);

/// `rows` with the link values `principal` may not see hidden, record type by record type (the
/// rule depends on the record type's links), in their order.
async fn hide_by_record_type(
    conn: &mut PgConnection,
    schema: &Schema,
    (principal, rows): (Principal, Vec<ActivityEntry>),
) -> Result<Vec<ActivityEntry>, AuditLogError> {
    let mut placed: Vec<Option<ActivityEntry>> = rows.iter().map(|_| None).collect();
    let mut groups: BTreeMap<String, Vec<PlacedEntry>> = BTreeMap::new();
    for (position, row) in rows.into_iter().enumerate() {
        groups.entry(row.record_type).or_default().push(((position, row.record_id), row.entry));
    }
    for (record_type, group) in groups {
        let (keys, mut entries): (Vec<(usize, i64)>, Vec<HistoryEntry>) = group.into_iter().unzip();
        hide_links_of(conn, schema, ((principal, &record_type), &mut entries)).await?;
        for ((position, record_id), entry) in keys.into_iter().zip(entries) {
            if let Some(slot) = placed.get_mut(position) {
                *slot = Some(ActivityEntry { record_type: record_type.clone(), record_id, entry });
            }
        }
    }
    Ok(placed.into_iter().flatten().collect())
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::clock::Timestamp;
    use erpcraft_core::audit::{Changes, Operation};

    use super::*;
    use crate::read::StoredActor;

    fn row(id: i64) -> ActivityEntry {
        ActivityEntry {
            record_type: "company".to_owned(),
            record_id: 1,
            entry: HistoryEntry {
                id: AuditId(id),
                record_name: Some("Test Co".to_owned()),
                operation: Operation::Change,
                actor: StoredActor::User(UserId(3)),
                agent: None,
                recorded_at: Timestamp::from_unix_micros(0),
                changes: Changes::default(),
                hidden: Vec::new(),
            },
        }
    }

    fn ids(rows: &[ActivityEntry]) -> Vec<i64> {
        rows.iter().map(|row| row.entry.id.0).collect()
    }

    fn scan_of(shown: &[i64], (last_scanned, exhausted): (i64, bool)) -> Scan {
        Scan {
            shown: shown.iter().copied().map(row).collect(),
            scanned: 0,
            last_scanned: Some(AuditId(last_scanned)),
            exhausted,
        }
    }

    #[test]
    fn a_full_page_with_more_shown_rows_ends_at_its_last_row() {
        // Rows 8 and 6 were left out; the page is full all the same.
        let (page, next) = scan_of(&[9, 7, 5], (2, false)).finish(2);
        assert_eq!((ids(&page), next), (vec![9, 7], Some(AuditId(7))));
    }

    #[test]
    fn the_last_page_has_no_cursor_even_when_full() {
        let (page, next) = scan_of(&[9, 7], (1, true)).finish(2);
        assert_eq!((ids(&page), next), (vec![9, 7], None));
        let (empty, none) = scan_of(&[], (1, true)).finish(2);
        assert_eq!((ids(&empty), none), (Vec::new(), None));
    }

    #[test]
    fn a_scan_stopped_at_its_bound_goes_on_after_the_last_row_read() {
        let (page, next) = scan_of(&[9], (4, false)).finish(2);
        assert_eq!((ids(&page), next), (vec![9], Some(AuditId(4))));
    }

    #[test]
    fn a_scan_stops_past_a_page_when_nothing_is_left_or_at_its_bound() {
        assert!(!scan_of(&[9, 8], (8, false)).is_done(2));
        assert!(scan_of(&[9, 8, 7], (7, false)).is_done(2));
        assert!(scan_of(&[], (1, true)).is_done(2));
        let bounded = Scan { scanned: MAX_SCANNED_ROWS, ..scan_of(&[], (1, false)) };
        assert!(bounded.is_done(2));
    }
}
