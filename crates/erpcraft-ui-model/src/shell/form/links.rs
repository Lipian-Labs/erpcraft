// SPDX-License-Identifier: AGPL-3.0-only
//! Link ids on a form's writes (#90). A record read carries each link's id next to its name in
//! `_links` ([`LINKS_KEY`]: in the record for its own link fields, in each row of a table field
//! for the row's), and a write that sends an entry back links by that id, so a link the form
//! sends as it read it still names the record it was read with, whatever that record is called
//! by then. An entry is `{"id": <id>, "name": <name as read>}`.
//!
//! The body a stored or single record's save sends gets, from the record the form last read or
//! saved:
//!
//! - **The record's own links.** For every link field the body sends whose value is still the
//!   name the entry was read under, that entry, under `_links`. A link the user changed or
//!   emptied, a link field the body does not send and a link read empty get none: they are
//!   sent by name only (or not at all), and the server looks the name up.
//! - **Rows.** A row of a table field the body sends keeps the entries it carries (a row shown
//!   in a snapshot carries its `_links` as read, so the entry travels with the row wherever it
//!   is moved to) for the links that still hold the name read, and only where the record read
//!   holds that very entry, for that field, in some row of the same table field. A row with no
//!   `_links` (one the user added) and a link changed in a row get none.
//!
//! An id is never made up: every entry sent is one the read gave, whole. A `_links` left with
//! no entry is not sent. A record read without `_links` of its own (a record type with no
//! link fields) has its own level left as the body has it; its rows follow the rule for rows
//! all the same, since a record with no link fields can have rows that link, so an entry a row
//! carries that the read did not give is taken out there too.

use erpcraft_api::LINKS_KEY;
use serde_json::Value;

use crate::RecordBody;

use super::FormScreen;

/// The key of the linked record's id in an entry of `_links`.
const ID: &str = "id";

/// The key of the linked record's name, as read, in an entry of `_links`.
const NAME: &str = "name";

impl FormScreen {
    /// `body`, about to be sent as a save of the loaded record, with the entries the record
    /// was read with for the links it still sends as read, and no other.
    pub(super) fn with_read_links(&self, mut body: RecordBody) -> RecordBody {
        if let Some(read) = &self.loaded {
            keep_read_links(&mut body, read);
        }
        body
    }
}

/// Leaves in `body`, a write of the record read as `read`, exactly the `_links` entries `read`
/// gave for the links `body` still sends under the name read: the record's own, and those of
/// each row it sends.
fn keep_read_links(body: &mut RecordBody, read: &RecordBody) {
    for (table, value) in body.iter_mut() {
        let Value::Array(rows) = value else { continue };
        let read_rows = read.get(table).and_then(Value::as_array).map(Vec::as_slice);
        let read_rows = read_rows.unwrap_or_default();
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            keep_row_links(row, read_rows);
        }
    }
    let Some(read_links) = read.get(LINKS_KEY).and_then(Value::as_object) else { return };
    let kept: RecordBody = read_links
        .iter()
        .filter(|(field, entry)| still_named(entry, body.get(field.as_str())))
        .map(|(field, entry)| (field.clone(), entry.clone()))
        .collect();
    set_links(body, kept);
}

/// Leaves in `row`, sent in a table field read as `read_rows`, the entries it carries that
/// still name its links and that some row read holds for the same field.
fn keep_row_links(row: &mut RecordBody, read_rows: &[Value]) {
    let Some(carried) = row.remove(LINKS_KEY) else { return };
    let Value::Object(carried) = carried else { return };
    let kept: RecordBody = carried
        .into_iter()
        .filter(|(field, entry)| {
            still_named(entry, row.get(field.as_str())) && was_read(read_rows, field, entry)
        })
        .collect();
    set_links(row, kept);
}

/// Whether some row of `read_rows` holds `entry` for link field `field`.
fn was_read(read_rows: &[Value], field: &str, entry: &Value) -> bool {
    let mut read_entries = read_rows.iter().filter_map(|row| row.get(LINKS_KEY)?.get(field));
    read_entries.any(|read| read == entry)
}

/// Whether `entry` names a record by id and `value`, the link field as sent, still holds the
/// name the entry was read under.
fn still_named(entry: &Value, value: Option<&Value>) -> bool {
    let has_id = entry.get(ID).is_some_and(Value::is_i64);
    let read_name = entry.get(NAME).and_then(Value::as_str);
    has_id && read_name.is_some() && read_name == value.and_then(Value::as_str)
}

/// Puts `kept` as the `_links` of `values` (a record or a row), or no `_links` when it is empty.
fn set_links(values: &mut RecordBody, kept: RecordBody) {
    if kept.is_empty() {
        values.remove(LINKS_KEY);
    } else {
        values.insert(LINKS_KEY.to_owned(), Value::Object(kept));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn body(value: Value) -> RecordBody {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    /// `sent` after the links read with `read` were put back.
    fn sent_with_links(sent: Value, read: &Value) -> Value {
        let mut sent = body(sent);
        keep_read_links(&mut sent, &body(read.clone()));
        Value::Object(sent)
    }

    /// An order as read: its own link to a customer, and two lines, each linking to an item
    /// and a warehouse.
    fn order() -> Value {
        json!({
            "id": 4, "name": "ORD-4", "customer": "Initech", "note": null,
            "_links": {"customer": {"id": 11, "name": "Initech"}},
            "lines": [
                {"item": "Bolt", "warehouse": "Main", "qty": 2,
                 "_links": {"item": {"id": 21, "name": "Bolt"},
                            "warehouse": {"id": 31, "name": "Main"}}},
                {"item": "Nut", "warehouse": null, "qty": 5,
                 "_links": {"item": {"id": 22, "name": "Nut"}, "warehouse": null}}
            ]
        })
    }

    #[test]
    fn a_link_sent_as_read_carries_its_entry() {
        let sent = json!({"customer": "Initech", "note": "Urgent"});
        let expected = json!({
            "customer": "Initech", "note": "Urgent",
            "_links": {"customer": {"id": 11, "name": "Initech"}}
        });
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn a_link_changed_emptied_or_not_sent_carries_none() {
        let changed = json!({"customer": "Globex"});
        assert_eq!(sent_with_links(changed.clone(), &order()), changed);
        let emptied = json!({"customer": null});
        assert_eq!(sent_with_links(emptied.clone(), &order()), emptied);
        let not_sent = json!({"note": "Urgent"});
        assert_eq!(sent_with_links(not_sent.clone(), &order()), not_sent);
    }

    #[test]
    fn an_entry_the_body_carries_for_a_changed_link_is_taken_out() {
        // A record written whole starts from the record read, `_links` and all.
        let sent = json!({
            "customer": "Globex", "note": null,
            "_links": {"customer": {"id": 11, "name": "Initech"}}
        });
        let expected = json!({"customer": "Globex", "note": null});
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn a_row_sent_as_read_carries_its_entries_and_a_link_read_empty_none() {
        let lines = order()["lines"].clone();
        let sent = json!({"lines": lines});
        let expected = json!({"lines": [
            {"item": "Bolt", "warehouse": "Main", "qty": 2,
             "_links": {"item": {"id": 21, "name": "Bolt"},
                        "warehouse": {"id": 31, "name": "Main"}}},
            {"item": "Nut", "warehouse": null, "qty": 5,
             "_links": {"item": {"id": 22, "name": "Nut"}}}
        ]});
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn a_link_changed_in_a_row_and_a_row_added_carry_none() {
        let sent = json!({"lines": [
            {"item": "Washer", "warehouse": "Main", "qty": 2,
             "_links": {"item": {"id": 21, "name": "Bolt"},
                        "warehouse": {"id": 31, "name": "Main"}}},
            {"item": "Nut", "warehouse": "Main", "qty": 1}
        ]});
        let expected = json!({"lines": [
            {"item": "Washer", "warehouse": "Main", "qty": 2,
             "_links": {"warehouse": {"id": 31, "name": "Main"}}},
            {"item": "Nut", "warehouse": "Main", "qty": 1}
        ]});
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn a_row_moved_keeps_its_own_entries() {
        let sent = json!({"lines": [
            {"item": "Nut", "warehouse": null, "qty": 5,
             "_links": {"item": {"id": 22, "name": "Nut"}, "warehouse": null}},
            {"item": "Screw", "warehouse": null, "qty": 1},
            {"item": "Bolt", "warehouse": "Main", "qty": 2,
             "_links": {"item": {"id": 21, "name": "Bolt"},
                        "warehouse": {"id": 31, "name": "Main"}}}
        ]});
        let expected = json!({"lines": [
            {"item": "Nut", "warehouse": null, "qty": 5,
             "_links": {"item": {"id": 22, "name": "Nut"}}},
            {"item": "Screw", "warehouse": null, "qty": 1},
            {"item": "Bolt", "warehouse": "Main", "qty": 2,
             "_links": {"item": {"id": 21, "name": "Bolt"},
                        "warehouse": {"id": 31, "name": "Main"}}}
        ]});
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn an_entry_the_read_did_not_give_is_never_sent() {
        // Another id for the name, an entry with no name, the record's own entry in a row, a
        // row's entry in another table field, and a `_links` that is no object.
        let sent = json!({
            "lines": [
                {"item": "Bolt", "warehouse": "Main", "customer": "Initech",
                 "_links": {"item": {"id": 99, "name": "Bolt"}, "warehouse": {"id": 31},
                            "customer": {"id": 11, "name": "Initech"}}},
                {"item": "Nut", "_links": [{"id": 22, "name": "Nut"}]}
            ],
            "returns": [{"item": "Bolt", "_links": {"item": {"id": 21, "name": "Bolt"}}}]
        });
        let expected = json!({
            "lines": [
                {"item": "Bolt", "warehouse": "Main", "customer": "Initech"},
                {"item": "Nut"}
            ],
            "returns": [{"item": "Bolt"}]
        });
        assert_eq!(sent_with_links(sent, &order()), expected);
    }

    #[test]
    fn a_record_read_without_links_gives_the_body_as_it_was() {
        let read = json!({
            "id": 4, "name": "ORD-4", "customer": "Initech", "note": null,
            "lines": [{"item": "Bolt", "warehouse": "Main", "qty": 2}]
        });
        let sent = json!({
            "customer": "Initech", "note": "Urgent",
            "lines": [{"item": "Bolt", "warehouse": "Main", "qty": 2}]
        });
        assert_eq!(sent_with_links(sent.clone(), &read), sent);
    }

    #[test]
    fn rows_follow_their_rule_when_the_record_has_no_links_of_its_own() {
        // The record has no link fields, so no `_links`; its rows link to items.
        let read = json!({
            "id": 4, "name": "ORD-4", "note": null,
            "lines": [{"item": "Bolt", "qty": 2, "_links": {"item": {"id": 21, "name": "Bolt"}}}]
        });
        let sent = json!({
            "note": "Urgent",
            "lines": [
                {"item": "Bolt", "qty": 2, "_links": {"item": {"id": 21, "name": "Bolt"}}},
                {"item": "Nut", "qty": 1, "_links": {"item": {"id": 99, "name": "Nut"}}}
            ]
        });
        let expected = json!({
            "note": "Urgent",
            "lines": [
                {"item": "Bolt", "qty": 2, "_links": {"item": {"id": 21, "name": "Bolt"}}},
                {"item": "Nut", "qty": 1}
            ]
        });
        assert_eq!(sent_with_links(sent, &read), expected);
    }
}
