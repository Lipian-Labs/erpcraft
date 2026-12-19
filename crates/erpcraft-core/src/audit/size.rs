// SPDX-License-Identifier: AGPL-3.0-only
//! [`encode_within`]: an audit row's `changes` as JSON text, kept under a size limit
//! ([`MAX_CHANGES_BYTES`]) without ever refusing the row.
//!
//! - **Why a limit.** A text field can hold any length, and a create or delete of a record with
//!   hundreds of table rows lists every value, so one row could grow without bound. The audit log
//!   is read a page at a time (a history, a user's activity, the change feed's deletes); a page of
//!   rows of many megabytes each would make every one of those reads slow and large.
//! - **The limit**, 1 MiB of compact JSON, is the server's default largest request body: every
//!   value a single request can send fits whole in a create's row, and a realistic document (an
//!   invoice of a few hundred lines with every field set) stays well under it. Only a change of a
//!   very long text, or of a record far larger than one request can send, passes it.
//! - **What gives way, in order.** Past the limit, values are left out first, largest first (by
//!   the bytes leaving them out saves), each field marked `{"kind": "omitted", "field": ...}`, in
//!   the record's own fields and in table rows alike, until the row fits: the small values
//!   (a status, an amount, a link) are the ones kept. If every value is gone and it still does
//!   not fit (thousands of table rows), the row changes of whole tables go, largest table first,
//!   each table named in [`Changes::omitted_rows`]. The names of the record's own fields that
//!   changed are never left out: the change feed sends them and a history lists them.
//! - **Never refused.** What is left after that (the record's own field names and the omitted
//!   tables' names) is bounded by the record type's definition, not by this limit, and is written
//!   even if it passes it: a write never fails or loses its row for the limit. For that reason
//!   the database does not check the limit too.
//! - The sizes are of `serde_json`'s compact text, the text erpcraft-audit sends; Postgres keeps
//!   `jsonb` in its own form, so the stored size differs a little. Leaving out an element of a
//!   JSON array changes the text by exactly the difference of the two elements' texts, so the
//!   first pass works out its savings without writing the whole row again for each value.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::changes::{Changes, FieldChange, RowChange};

/// The most bytes an audit row's `changes` may take as compact JSON before values are left out:
/// 1 MiB, the server's default largest request body.
pub const MAX_CHANGES_BYTES: usize = 1_048_576;

/// Where a value change is in a [`Changes`]: a field of the record, or field `.1` of row `.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Field(usize),
    Row(usize, usize),
}

/// `changes` as compact JSON text of at most `max_bytes` bytes when leaving out values, and then
/// whole tables' row changes, can bring it there (the module docs say in which order); otherwise
/// with all of those left out, whatever its size.
///
/// # Errors
/// serde's, if the changes can't be written as JSON (they always can: every key is a string).
pub fn encode_within(mut changes: Changes, max_bytes: usize) -> Result<String, serde_json::Error> {
    let text = serde_json::to_string(&changes)?;
    if text.len() <= max_bytes {
        return Ok(text);
    }
    omit_values(&mut changes, text.len().saturating_sub(max_bytes))?;
    let text = serde_json::to_string(&changes)?;
    if text.len() <= max_bytes {
        return Ok(text);
    }
    omit_tables(&mut changes, max_bytes)
}

/// Replaces value changes with [`FieldChange::Omitted`], those that save the most bytes first
/// (in form order among equals), until at least `excess` bytes are saved or none is left.
fn omit_values(changes: &mut Changes, excess: usize) -> Result<(), serde_json::Error> {
    let mut candidates = value_savings(changes)?;
    // Stable: equal savings keep their form order.
    candidates.sort_by(|(left, _), (right, _)| right.cmp(left));
    let mut saved: usize = 0;
    for (saving, place) in candidates {
        if saved >= excess {
            break;
        }
        if let Some(change) = change_at(changes, place) {
            let field = change.field().to_owned();
            *change = FieldChange::Omitted { field };
            saved = saved.saturating_add(saving);
        }
    }
    Ok(())
}

/// Each value change of `changes` with the bytes leaving its values out would save.
fn value_savings(changes: &Changes) -> Result<Vec<(usize, Place)>, serde_json::Error> {
    let mut savings = Vec::new();
    for (index, change) in changes.fields.iter().enumerate() {
        if let Some(saving) = saving_of(change)? {
            savings.push((saving, Place::Field(index)));
        }
    }
    for (row, row_change) in changes.rows.iter().enumerate() {
        for (index, change) in row_change.fields.iter().enumerate() {
            if let Some(saving) = saving_of(change)? {
                savings.push((saving, Place::Row(row, index)));
            }
        }
    }
    Ok(savings)
}

/// The bytes saved by writing `change` as omitted, or `None` when it holds no value.
fn saving_of(change: &FieldChange) -> Result<Option<usize>, serde_json::Error> {
    let FieldChange::Value { field, .. } = change else { return Ok(None) };
    let omitted = FieldChange::Omitted { field: field.clone() };
    Ok(Some(encoded_len(change)?.saturating_sub(encoded_len(&omitted)?)))
}

/// The value change at `place`.
fn change_at(changes: &mut Changes, place: Place) -> Option<&mut FieldChange> {
    match place {
        Place::Field(index) => changes.fields.get_mut(index),
        Place::Row(row, index) => {
            changes.rows.get_mut(row).and_then(|row| row.fields.get_mut(index))
        }
    }
}

/// Leaves out the row changes of whole tables, the largest first, naming each in
/// [`Changes::omitted_rows`] (in form order), until the text fits `max_bytes` or no row is left;
/// the text.
fn omit_tables(changes: &mut Changes, max_bytes: usize) -> Result<String, serde_json::Error> {
    let order = table_order(&changes.rows);
    let mut by_size = table_sizes(&changes.rows)?;
    by_size.sort_by(|(left, _), (right, _)| right.cmp(left));
    let mut dropped = BTreeSet::new();
    for (_, table) in by_size {
        changes.rows.retain(|row| row.table != table);
        dropped.insert(table);
        let named = order.iter().filter(|name| dropped.contains(*name));
        changes.omitted_rows = named.cloned().collect();
        let text = serde_json::to_string(&*changes)?;
        if text.len() <= max_bytes {
            return Ok(text);
        }
    }
    serde_json::to_string(&*changes)
}

/// The tables of `rows`, each once, in the order they first appear (form order).
fn table_order(rows: &[RowChange]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for row in rows {
        if !order.contains(&row.table) {
            order.push(row.table.clone());
        }
    }
    order
}

/// Each table of `rows` with the bytes its row changes take, in form order.
fn table_sizes(rows: &[RowChange]) -> Result<Vec<(usize, String)>, serde_json::Error> {
    let mut sizes: BTreeMap<&str, usize> = BTreeMap::new();
    for row in rows {
        let size = sizes.entry(row.table.as_str()).or_default();
        *size = size.saturating_add(encoded_len(row)?);
    }
    let order = table_order(rows);
    Ok(order
        .into_iter()
        .map(|table| (sizes.get(table.as_str()).copied().unwrap_or_default(), table))
        .collect())
}

/// The length of `value` as compact JSON.
fn encoded_len(value: &impl Serialize) -> Result<usize, serde_json::Error> {
    Ok(serde_json::to_vec(value)?.len())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::audit::RowKind;

    fn value(field: &str, new: Value) -> FieldChange {
        FieldChange::Value { field: field.to_owned(), old: Value::Null, new }
    }

    fn omitted(field: &str) -> FieldChange {
        FieldChange::Omitted { field: field.to_owned() }
    }

    fn long(bytes: usize) -> Value {
        Value::String("x".repeat(bytes))
    }

    fn decoded(text: &str) -> Changes {
        serde_json::from_str(text).unwrap()
    }

    /// A record whose notes are long, with a short status and two table rows.
    fn with_rows(note_bytes: usize, row_bytes: usize) -> Changes {
        let row = |idx| RowChange {
            table: "items".to_owned(),
            idx,
            row: RowKind::Added,
            fields: vec![value("item", json!("A")), value("description", long(row_bytes))],
        };
        Changes {
            fields: vec![value("status", json!("Open")), value("notes", long(note_bytes))],
            rows: vec![row(1), row(2)],
            ..Changes::default()
        }
    }

    #[test]
    fn a_row_under_or_at_the_limit_is_written_as_it_is() {
        let changes = with_rows(100, 100);
        let whole = serde_json::to_string(&changes).unwrap();
        assert_eq!(encode_within(changes.clone(), MAX_CHANGES_BYTES).unwrap(), whole);
        assert_eq!(encode_within(changes, whole.len()).unwrap(), whole);
    }

    #[test]
    fn past_the_limit_the_largest_values_go_first_and_the_names_stay() {
        let changes = with_rows(5_000, 3_000);
        let whole = serde_json::to_string(&changes).unwrap().len();
        // Leaving the notes out is enough; the rows' descriptions stay.
        let limit = whole.saturating_sub(1_000);
        let text = encode_within(changes, limit).unwrap();
        assert!(text.len() <= limit, "{} > {limit}", text.len());
        let kept = decoded(&text);
        assert_eq!(kept.fields, [value("status", json!("Open")), omitted("notes")]);
        assert_eq!(kept.rows.len(), 2);
        assert!(kept.rows.iter().all(|row| row.fields[1] == value("description", long(3_000))));
        assert!(kept.omitted_rows.is_empty());
    }

    #[test]
    fn values_in_table_rows_are_left_out_too_largest_first() {
        let changes = with_rows(100, 3_000);
        let whole = serde_json::to_string(&changes).unwrap().len();
        // One description is not enough: both go, the notes (smaller) stay.
        let limit = whole.saturating_sub(4_000);
        let kept = decoded(&encode_within(changes, limit).unwrap());
        assert_eq!(kept.fields, [value("status", json!("Open")), value("notes", long(100))]);
        for row in &kept.rows {
            assert_eq!(row.fields, [value("item", json!("A")), omitted("description")]);
        }
    }

    #[test]
    fn when_values_are_not_enough_whole_tables_go_and_are_named() {
        let changes = with_rows(10, 10);
        // Too small for anything but the record's own field names.
        let text = encode_within(changes, 60).unwrap();
        let kept = decoded(&text);
        assert_eq!(kept.fields, [omitted("status"), omitted("notes")]);
        assert!(kept.rows.is_empty());
        assert_eq!(kept.omitted_rows, ["items"]);
        // Past the limit still: what is left is written, never refused.
        assert!(text.len() > 60, "{text}");
    }

    #[test]
    fn the_marker_and_the_omitted_tables_read_back_and_older_rows_still_read() {
        let changes = Changes {
            fields: vec![omitted("notes")],
            omitted_rows: vec!["items".to_owned()],
            ..Changes::default()
        };
        let text = serde_json::to_string(&changes).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"fields": [{"kind": "omitted", "field": "notes"}], "rows": [],
                   "omitted_rows": ["items"]})
        );
        assert_eq!(decoded(&text), changes);
        let older = decoded(r#"{"fields": [], "rows": []}"#);
        assert!(older.omitted_rows.is_empty() && older.is_empty());
        let plain = serde_json::to_string(&Changes::default()).unwrap();
        assert_eq!(plain, r#"{"fields":[],"rows":[]}"#, "no key when nothing was left out");
    }
}
