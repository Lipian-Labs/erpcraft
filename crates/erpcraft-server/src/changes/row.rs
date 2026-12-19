// SPDX-License-Identifier: AGPL-3.0-only
//! [`FeedRow`]: one audit row as the feed hands it to every connection, worked out once by the
//! reader: its position, tenant, record, operation, the names of the fields it changed and its
//! time in ISO 8601.
//!
//! The field names come from the row's `changes` (`erpcraft_core::audit::Changes`): the record's
//! own fields by name and each table field whose rows changed by the table field's name (those
//! whose row changes were left out for size too, `omitted_rows`), sorted and without repeats; a
//! field whose values were left out for size is named as any other. Names only: the values stay
//! in the audit log. A create and a delete list none (the change is the whole record). Sensitive
//! fields never reach the audit log, so their names never reach the feed.

use erpcraft_api::Operation;
use erpcraft_auth::clock::Timestamp;
use erpcraft_core::audit::{self, Changes};

use super::cursor::Position;
use super::error::FeedError;
use crate::auth::iso_8601;

/// One audit row as `super::source` reads it: txid, id, tenant, record type, record id,
/// operation, time in microseconds since the epoch, changes as JSON text.
pub(crate) type RawRow = (i64, i64, i64, String, i64, String, i64, String);

/// One audit row, ready to be matched against subscriptions and sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FeedRow {
    /// Where it is in the feed.
    pub(crate) position: Position,
    /// The record's tenant.
    pub(crate) tenant_id: i64,
    /// The record's record type, by its name in the schema.
    pub(crate) record_type: String,
    /// The record's id (for a single record type, its tenant's id, as erpcraft-records writes).
    pub(crate) record_id: i64,
    /// What happened.
    pub(crate) operation: Operation,
    /// The names of the fields that changed, sorted, without repeats.
    pub(crate) fields: Vec<String>,
    /// When, ISO 8601 in UTC.
    pub(crate) at: String,
}

/// The position of `raw`, which can always be read, so a row that fails to parse is still
/// stepped over.
pub(crate) fn position_of(raw: &RawRow) -> Position {
    Position { txid: raw.0, id: raw.1 }
}

/// `raw` as a [`FeedRow`].
///
/// # Errors
/// [`FeedError::Corrupt`] for an operation the audit log does not know, [`FeedError::Changes`]
/// for changes that are not erpcraft-audit's JSON, [`FeedError::Time`] for a time outside the
/// calendar.
pub(crate) fn parse_row(raw: RawRow) -> Result<FeedRow, FeedError> {
    let position = position_of(&raw);
    let (_, _, tenant_id, record_type, record_id, operation, micros, changes) = raw;
    let operation = audit::Operation::parse(&operation)
        .map(api_operation)
        .ok_or(FeedError::Corrupt { column: "operation" })?;
    let fields = changed_fields(operation, &changes).map_err(FeedError::Changes)?;
    let at = iso_8601(Timestamp::from_unix_micros(micros)).map_err(FeedError::Time)?;
    Ok(FeedRow { position, tenant_id, record_type, record_id, operation, fields, at })
}

/// The audit log's operation as the wire's (the feed's events and a record's history).
pub(crate) fn api_operation(operation: audit::Operation) -> Operation {
    match operation {
        audit::Operation::Create => Operation::Create,
        audit::Operation::Change => Operation::Change,
        audit::Operation::Delete => Operation::Delete,
        audit::Operation::Submit => Operation::Submit,
        audit::Operation::Cancel => Operation::Cancel,
    }
}

/// The names of the fields `changes` (an audit row's JSON) says changed, sorted, without
/// repeats; none for a create or a delete.
///
/// # Errors
/// serde's, for JSON that is not [`Changes`].
pub(crate) fn changed_fields(
    operation: Operation,
    changes: &str,
) -> Result<Vec<String>, serde_json::Error> {
    if matches!(operation, Operation::Create | Operation::Delete) {
        return Ok(Vec::new());
    }
    let changes: Changes = serde_json::from_str(changes)?;
    let own = changes.fields.iter().map(|change| change.field().to_owned());
    let tables = changes.rows.iter().map(|row| row.table.clone());
    // Tables whose row changes were left out for size still changed.
    let tables = tables.chain(changes.omitted_rows.iter().cloned());
    let mut names: Vec<String> = own.chain(tables).collect();
    names.sort();
    names.dedup();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGES: &str = r#"{
        "fields": [
            {"kind": "value", "field": "title", "old": "A", "new": "B"},
            {"kind": "personal", "field": "email"},
            {"kind": "value", "field": "abbr", "old": "X", "new": "Y"}
        ],
        "rows": [
            {"table": "items", "idx": 2, "row": "added",
             "fields": [{"kind": "value", "field": "qty", "old": null, "new": 3}]},
            {"table": "items", "idx": 3, "row": "removed", "fields": []},
            {"table": "accounts", "idx": 1, "row": "changed", "fields": []}
        ]
    }"#;

    #[test]
    fn a_change_names_its_fields_and_tables_sorted_once_each_and_never_a_value() {
        let fields = changed_fields(Operation::Change, CHANGES).unwrap();
        assert_eq!(fields, ["abbr", "accounts", "email", "items", "title"]);
        let joined = fields.concat();
        for value in ["\"A\"", "\"B\"", "qty", "3"] {
            assert!(!joined.contains(value), "{value} leaked: {joined}");
        }
    }

    #[test]
    fn fields_and_tables_left_out_for_size_are_still_named() {
        let trimmed = r#"{"fields": [{"kind": "omitted", "field": "notes"}], "rows": [],
                          "omitted_rows": ["items"]}"#;
        assert_eq!(changed_fields(Operation::Change, trimmed).unwrap(), ["items", "notes"]);
    }

    #[test]
    fn a_create_and_a_delete_name_no_field() {
        for operation in [Operation::Create, Operation::Delete] {
            assert!(changed_fields(operation, CHANGES).unwrap().is_empty(), "{operation:?}");
        }
        assert_eq!(changed_fields(Operation::Submit, r#"{"fields": []}"#).unwrap().len(), 0);
    }

    #[test]
    fn changes_that_are_not_the_audit_logs_json_are_an_error() {
        assert!(changed_fields(Operation::Change, "[1, 2]").is_err());
        assert!(changed_fields(Operation::Change, r#"{"fields": [{"field": "x"}]}"#).is_err());
    }

    fn raw(operation: &str, micros: i64) -> RawRow {
        let changes = r#"{"fields": [{"kind": "value", "field": "abbr", "old": "a", "new": "b"}]}"#;
        (900, 7, 1, "company".to_owned(), 42, operation.to_owned(), micros, changes.to_owned())
    }

    #[test]
    fn a_row_is_read_with_its_time_in_iso_8601() {
        // 1 768 469 400 s is 2026-01-15T09:30:00Z (see `auth::time`'s test); the micros go.
        let row = parse_row(raw("change", 1_768_469_400_250_000)).unwrap();
        assert_eq!(row.position, Position { txid: 900, id: 7 });
        assert_eq!((row.tenant_id, row.record_type.as_str(), row.record_id), (1, "company", 42));
        assert_eq!(row.operation, Operation::Change);
        assert_eq!(row.fields, ["abbr"]);
        assert_eq!(row.at, "2026-01-15T09:30:00Z");
    }

    #[test]
    fn an_unknown_operation_is_corrupt_but_its_position_is_still_known() {
        let bad = raw("rename", 0);
        assert_eq!(position_of(&bad), Position { txid: 900, id: 7 });
        assert!(matches!(parse_row(bad), Err(FeedError::Corrupt { column: "operation" })));
    }
}
