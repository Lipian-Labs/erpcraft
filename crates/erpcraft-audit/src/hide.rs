// SPDX-License-Identifier: AGPL-3.0-only
//! Link values a history's reader may not see, hidden page by page.
//!
//! Read is decided on the record as it is now, but a row's `changes` can hold link values the
//! record held once: a company or a currency the reader's user permissions would not let them
//! reach today. Each old and new value of a link field of the record itself is checked by the
//! rule a read applies to the record's links (`erpcraft_permissions::link_restrictions`, which is
//! `erpcraft_core::permissions::link_restrictions`), and one outside it is replaced by `null`, its
//! field named in the row's [`HistoryEntry::hidden`], so "was empty" and "not shown" differ.
//!
//! - Rows are never dropped: the page keeps its length and its cursor, so neither the paging nor
//!   the count of rows says anything about what was hidden.
//! - Links hold names in the audit log (the record as it was read back after the write), and
//!   user permissions name ids, so a name is looked up in the target's table as it is now. A
//!   name no record has any more (renamed or deleted) cannot be shown to be allowed, and is
//!   hidden; a value that is not a name (only someone acting outside the application could have
//!   stored one) is hidden too. An empty value is never hidden, as an empty link always passes.
//! - A name can pass from one record to another: records are named by a field (a company by its
//!   name), and changing that field renames the record, so the record that had a name when the
//!   row was written may be gone or renamed and another record have the name now. Every record
//!   table has `created_at` (the start of the creating transaction, as the row's `recorded_at`
//!   is the start of its own), so a name whose record now was created after the row was
//!   recorded cannot be the record the row meant, and is hidden; one created in the same
//!   transaction as the row (equal times) is shown.
//! - What is not promised: a record that existed before the row and was renamed onto the name
//!   afterwards (or a record created by a transaction that began before the row's but committed
//!   after it) passes that test, and its name is shown if the reader may read it, though the row
//!   meant another record. The name shown is then the name of a record the reader may read now,
//!   which is all the reader learns. `created_at` is set by the database's default; nothing in
//!   the application writes it, but the application role is not refused it.
//! - Child rows' links are left as stored, as reading the record leaves them unchecked
//!   (`erpcraft_core::permissions`, the `record` module).
//! - One query for the reader's user permissions per page, and one per restricted link field
//!   that holds a name on the page, never one per row.
//! - The read check on the record and this must see one snapshot: the caller runs both in one
//!   transaction at `REPEATABLE READ` or stricter (the server's read-only transaction does).
//!   Otherwise a change committed between them (a user permission removed, a record renamed)
//!   could be seen by one and not the other, and a value hidden by the rule shown, or a record
//!   read whose history is then judged by other rules.

use std::collections::{BTreeMap, BTreeSet};

use erpcraft_auth::Principal;
use erpcraft_core::audit::FieldChange;
use erpcraft_core::permissions::LinkRestriction;
use erpcraft_meta::Schema;
use erpcraft_permissions::PermissionError;
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgConnection};

use crate::error::AuditLogError;
use crate::read::{HistoryEntry, HistoryRequest};

/// For each restricted link field, by name, the names on the page that name a record its reader
/// may see, each with when that record was created (microseconds since the epoch).
type Visible = BTreeMap<String, BTreeMap<String, i64>>;

/// Hides in `rows`, rows of `request`'s record, every link value outside the user permissions of
/// `request.principal`. The caller has made the read check on the record, in the same
/// transaction at `REPEATABLE READ` or stricter (the module docs say why).
///
/// # Errors
/// [`AuditLogError::Permission`] for a record type the schema lacks, or
/// [`AuditLogError::Database`].
pub(crate) async fn hide_restricted_links(
    conn: &mut PgConnection,
    schema: &Schema,
    (request, rows): (&HistoryRequest<'_>, &mut [HistoryEntry]),
) -> Result<(), AuditLogError> {
    hide_links_of(conn, schema, ((request.principal, request.record_type), rows)).await
}

/// As [`hide_restricted_links`], for `rows` of any records of `record_type` (a user's activity
/// hides its page record type by record type): every link value outside the user permissions of
/// `principal` hidden. The caller has decided read on each row's record, in the same
/// transaction at `REPEATABLE READ` or stricter.
///
/// # Errors
/// As [`hide_restricted_links`].
pub(crate) async fn hide_links_of(
    conn: &mut PgConnection,
    schema: &Schema,
    ((principal, record_type), rows): ((Principal, &str), &mut [HistoryEntry]),
) -> Result<(), AuditLogError> {
    if rows.is_empty() {
        return Ok(());
    }
    let restrictions =
        erpcraft_permissions::link_restrictions(&mut *conn, schema, (principal, record_type))
            .await?;
    let mut visible = Visible::new();
    for restriction in &restrictions {
        let names = names_on_page(rows, &restriction.field);
        let allowed = allowed_names(&mut *conn, schema, (principal, restriction), names).await?;
        visible.insert(restriction.field.clone(), allowed);
    }
    for row in rows.iter_mut() {
        hide_in_row(row, &visible);
    }
    Ok(())
}

/// Every name link field `field` holds, old or new, in the record's own changes of `rows`.
fn names_on_page(rows: &[HistoryEntry], field: &str) -> Vec<String> {
    let mut names = BTreeSet::new();
    for change in rows.iter().flat_map(|row| &row.changes.fields) {
        if let FieldChange::Value { field: changed, old, new } = change
            && changed == field
        {
            names.extend([old, new].into_iter().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    names.into_iter().collect()
}

/// Which of `names` name a record of `restriction.target` in the reader's tenant that the link
/// may hold, each with its record's `created_at` in microseconds (as `read` gives a row's
/// `recorded_at`), in one query.
async fn allowed_names(
    conn: &mut PgConnection,
    schema: &Schema,
    (principal, restriction): (Principal, &LinkRestriction),
    names: Vec<String>,
) -> Result<BTreeMap<String, i64>, AuditLogError> {
    if names.is_empty() {
        return Ok(BTreeMap::new());
    }
    let table = schema.table_ident(&restriction.target).map_err(PermissionError::Schema)?;
    // The table comes from the checked schema; the tenant, names and ids are binds.
    let sql = format!(
        "SELECT \"name\"::text, (extract(epoch FROM \"created_at\") * 1000000)::bigint FROM {} \
          WHERE \"tenant_id\" = $1 AND \"name\"::text = ANY($2) AND \"id\" = ANY($3)",
        table.quoted()
    );
    let found: Vec<(String, i64)> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(principal.tenant_id.0)
        .bind(names)
        .bind(restriction.allowed.clone())
        .fetch_all(conn)
        .await?;
    Ok(found.into_iter().collect())
}

/// Replaces with `null` each value of a restricted link field in `row` that `visible` does not
/// list, or whose record was created after the row was recorded, and names each such field once
/// in `row.hidden`, in the order of the changes.
fn hide_in_row(row: &mut HistoryEntry, visible: &Visible) {
    let recorded = row.recorded_at.unix_micros();
    for change in &mut row.changes.fields {
        let FieldChange::Value { field, old, new } = change else { continue };
        let Some(names) = visible.get(field.as_str()) else { continue };
        let mut was_hidden = false;
        for value in [old, new] {
            if !is_shown(value, (names, recorded)) {
                *value = Value::Null;
                was_hidden = true;
            }
        }
        if was_hidden && !row.hidden.contains(field) {
            row.hidden.push(field.clone());
        }
    }
}

/// `true` if a link's stored `value`, in a row recorded at `recorded` (microseconds), may be
/// shown: empty, or a name in `names` whose record was created no later than the row.
fn is_shown(value: &Value, (names, recorded): (&BTreeMap<String, i64>, i64)) -> bool {
    match value {
        Value::Null => true,
        Value::String(name) => names.get(name).is_some_and(|created| *created <= recorded),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::UserId;
    use erpcraft_auth::clock::Timestamp;
    use erpcraft_core::audit::{Changes, Operation};
    use serde_json::json;

    use super::*;
    use crate::read::StoredActor;
    use crate::write::AuditId;

    fn value_change(field: &str, (old, new): (Value, Value)) -> FieldChange {
        FieldChange::Value { field: field.to_owned(), old, new }
    }

    fn row(fields: Vec<FieldChange>) -> HistoryEntry {
        HistoryEntry {
            id: AuditId(1),
            record_name: Some("Test Co".to_owned()),
            operation: Operation::Change,
            actor: StoredActor::User(UserId(3)),
            agent: None,
            recorded_at: Timestamp::from_unix_micros(RECORDED),
            changes: Changes { fields, ..Changes::default() },
            hidden: Vec::new(),
        }
    }

    /// The test rows' `recorded_at`, in microseconds.
    const RECORDED: i64 = 0;

    /// `parent_company` restricted to `names`, each record created `created` microseconds after
    /// the epoch.
    fn visible_parent(names: &[&str], created: i64) -> Visible {
        let names = names.iter().map(|name| ((*name).to_owned(), created)).collect();
        BTreeMap::from([("parent_company".to_owned(), names)])
    }

    #[test]
    fn a_name_outside_the_restriction_becomes_null_and_its_field_is_named() {
        let mut entry = row(vec![
            value_change("parent_company", (json!("Other Co"), json!("Test Co"))),
            value_change("tax_id", (json!("T-1"), json!("T-2"))),
        ]);
        hide_in_row(&mut entry, &visible_parent(&["Test Co"], RECORDED));
        let expected = row(vec![
            value_change("parent_company", (Value::Null, json!("Test Co"))),
            value_change("tax_id", (json!("T-1"), json!("T-2"))),
        ]);
        assert_eq!(entry.changes, expected.changes);
        assert_eq!(entry.hidden, ["parent_company"]);
    }

    #[test]
    fn an_empty_link_and_an_allowed_name_are_shown_and_nothing_is_named() {
        let mut entry = row(vec![value_change("parent_company", (Value::Null, json!("Test Co")))]);
        let before = entry.clone();
        hide_in_row(&mut entry, &visible_parent(&["Test Co"], RECORDED));
        assert_eq!(entry, before);
        assert!(entry.hidden.is_empty());
    }

    #[test]
    fn a_value_that_is_not_a_name_is_hidden() {
        let mut entry = row(vec![value_change("parent_company", (json!(7), json!(["x"])))]);
        hide_in_row(&mut entry, &visible_parent(&[], RECORDED));
        let both_hidden = value_change("parent_company", (Value::Null, Value::Null));
        assert_eq!(entry.changes.fields, [both_hidden]);
        assert_eq!(entry.hidden, ["parent_company"]);
    }

    #[test]
    fn a_name_whose_record_now_was_created_after_the_row_is_hidden() {
        let moved = || row(vec![value_change("parent_company", (json!("Other Co"), Value::Null))]);
        let mut later = moved();
        hide_in_row(&mut later, &visible_parent(&["Other Co"], RECORDED.saturating_add(1)));
        let hidden = value_change("parent_company", (Value::Null, Value::Null));
        assert_eq!(later.changes.fields, [hidden]);
        assert_eq!(later.hidden, ["parent_company"]);
        let mut same_time = moved();
        hide_in_row(&mut same_time, &visible_parent(&["Other Co"], RECORDED));
        assert_eq!(same_time, moved());
    }

    #[test]
    fn a_page_gives_each_name_of_a_field_once() {
        let rows = [
            row(vec![value_change("parent_company", (json!("B"), json!("A")))]),
            row(vec![value_change("parent_company", (Value::Null, json!("B")))]),
            row(vec![value_change("tax_id", (json!("C"), json!("D")))]),
        ];
        assert_eq!(names_on_page(&rows, "parent_company"), ["A", "B"]);
        assert!(names_on_page(&rows, "country").is_empty());
    }
}
