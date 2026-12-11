// SPDX-License-Identifier: AGPL-3.0-only
//! Tests of the diff: each operation, child rows, the sensitive and personal rules, and the
//! record name. Every expected value is worked out by hand from the inputs beside it.

use erpcraft_meta::{Field, NamingRule, RecordType, Schema};
use serde_json::{Value, json};

use super::{AuditError, Changes, Diff, Event, Operation, Record, Values};

/// `thing`, named by its title, with an open, a personal and a sensitive field and two tables of
/// `thing_row` (one marked personal as a whole); `thing_row` has the same three kinds.
fn schema() -> Schema {
    let naming = NamingRule::Field { field: "title".to_owned() };
    let thing = RecordType::standalone("thing", "Thing", naming).section(
        None,
        vec![
            Field::data("title", "Title").required(),
            Field::int("count", "Count"),
            Field::date("due", "Due"),
            Field::data("phone", "Phone").personal(),
            Field::data("api_secret", "API Secret").sensitive(),
            Field::table("rows", "Rows", "thing_row"),
            Field::table("contacts", "Contacts", "thing_row").personal(),
        ],
    );
    let row = RecordType::child("thing_row", "Thing Row").section(
        None,
        vec![
            Field::data("item", "Item"),
            Field::int("qty", "Qty"),
            Field::data("note", "Note").personal(),
            Field::data("pin", "PIN").sensitive(),
        ],
    );
    Schema::new(vec![thing, row]).unwrap()
}

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// What `event` changed in a `thing`, as JSON (`null` for no row).
fn changes_json(event: &Event<'_>) -> Value {
    let schema = schema();
    let changes = Diff::new(&schema, "thing").unwrap().changes(event).unwrap();
    serde_json::to_value(changes).unwrap()
}

fn record<'v>(name: &'v str, values: &'v Values) -> Record<'v> {
    Record { name, values }
}

#[test]
fn a_create_lists_every_field_with_a_value_and_the_name() {
    let new = values(json!({
        "title": "T1", "count": 2, "due": "", "phone": "555-0100", "api_secret": "s3cret",
        "rows": [{"item": "bolt", "qty": 3, "note": "call Ann", "pin": "1234"}],
        "not_a_field": "ignored",
    }));
    let expected = json!({
        "fields": [
            {"kind": "value", "field": "title", "old": null, "new": "T1"},
            {"kind": "value", "field": "count", "old": null, "new": 2},
            {"kind": "personal", "field": "phone"},
            {"kind": "value", "field": "name", "old": null, "new": "T1"},
        ],
        "rows": [{"table": "rows", "idx": 1, "row": "added", "fields": [
            {"kind": "value", "field": "item", "old": null, "new": "bolt"},
            {"kind": "value", "field": "qty", "old": null, "new": 3},
            {"kind": "personal", "field": "note"},
        ]}],
    });
    assert_eq!(changes_json(&Event::Create(record("T1", &new))), expected);
}

#[test]
fn a_change_lists_only_the_fields_that_differ_with_old_and_new() {
    let old = values(json!({"title": "T1", "count": 2}));
    let new = values(json!({"title": "T1", "count": 3, "due": null}));
    let event = Event::Change { old: record("T1", &old), new: record("T1", &new) };
    let expected = json!({
        "fields": [{"kind": "value", "field": "count", "old": 2, "new": 3}],
        "rows": [],
    });
    assert_eq!(changes_json(&event), expected);
}

#[test]
fn a_change_that_changes_nothing_gives_no_row() {
    // A missing key, `null` and an empty date are all "no value"; keys that are no field, and a
    // sensitive field, are never compared, so a change to a secret alone leaves no trace.
    let old = values(json!({"title": "T1", "count": 2, "not_a_field": "a", "api_secret": "x"}));
    let new = values(json!({
        "title": "T1", "count": 2, "due": "", "not_a_field": "b", "api_secret": "y",
        "rows": null,
    }));
    let event = Event::Change { old: record("T1", &old), new: record("T1", &new) };
    assert_eq!(changes_json(&event), Value::Null);
}

#[test]
fn a_rename_is_a_change_of_the_name() {
    let old = values(json!({"title": "T1"}));
    let new = values(json!({"title": "T2"}));
    let event = Event::Change { old: record("T1", &old), new: record("T2", &new) };
    let expected = json!({
        "fields": [
            {"kind": "value", "field": "title", "old": "T1", "new": "T2"},
            {"kind": "value", "field": "name", "old": "T1", "new": "T2"},
        ],
        "rows": [],
    });
    assert_eq!(changes_json(&event), expected);
}

#[test]
fn a_delete_lists_the_values_the_record_ended_with() {
    let old = values(json!({"title": "T1", "count": 2, "phone": "555-0100"}));
    let expected = json!({
        "fields": [
            {"kind": "value", "field": "title", "old": "T1", "new": null},
            {"kind": "value", "field": "count", "old": 2, "new": null},
            {"kind": "personal", "field": "phone"},
            {"kind": "value", "field": "name", "old": "T1", "new": null},
        ],
        "rows": [],
    });
    assert_eq!(changes_json(&Event::Delete(record("T1", &old))), expected);
}

#[test]
fn submit_and_cancel_give_a_row_even_when_no_field_changed() {
    let same = values(json!({"title": "T1", "count": 2}));
    let sides = (record("T1", &same), record("T1", &same));
    let empty = json!({"fields": [], "rows": []});
    let submit = Event::Submit { old: sides.0, new: sides.1 };
    assert_eq!(changes_json(&submit), empty);
    let cancel = Event::Cancel { old: sides.0, new: sides.1 };
    assert_eq!(changes_json(&cancel), empty);
}

#[test]
fn child_rows_are_added_removed_and_changed_by_position() {
    let old = values(json!({"title": "T1", "rows": [
        {"item": "a", "qty": 1}, {"item": "b", "qty": 2}, {"item": "c"},
    ]}));
    let new = values(json!({
        "title": "T1",
        "rows": [{"item": "a", "qty": 1}, {"item": "b", "qty": 5}],
        "contacts": [{"item": "Ann", "qty": 1}],
    }));
    let event = Event::Change { old: record("T1", &old), new: record("T1", &new) };
    // Row 1 is the same on both sides, so it is left out.
    let expected = json!({"fields": [], "rows": [
        {"table": "rows", "idx": 2, "row": "changed", "fields": [
            {"kind": "value", "field": "qty", "old": 2, "new": 5},
        ]},
        {"table": "rows", "idx": 3, "row": "removed", "fields": [
            {"kind": "value", "field": "item", "old": "c", "new": null},
        ]},
        {"table": "contacts", "idx": 1, "row": "added", "fields": [
            {"kind": "personal", "field": "item"},
            {"kind": "personal", "field": "qty"},
        ]},
    ]});
    assert_eq!(changes_json(&event), expected);
}

/// One event of every operation on a `thing` holding secrets and personal data everywhere.
fn every_operation(check: impl Fn(Operation, &Value)) {
    let old = values(json!({
        "title": "T1", "phone": "555-0100", "api_secret": "s3cret-old",
        "rows": [{"item": "a", "note": "call Ann", "pin": "1234"}],
        "contacts": [{"item": "Bea Lopez"}],
    }));
    let new = values(json!({
        "title": "T1", "phone": "555-0199", "api_secret": "s3cret-new",
        "rows": [{"item": "a", "note": "call Cy", "pin": "5678"}, {"pin": "0000"}],
        "contacts": [{"item": "Bea Lopez-Ruiz"}],
    }));
    let (before, after) = (record("T1", &old), record("T1", &new));
    for event in [
        Event::Create(after),
        Event::Change { old: before, new: after },
        Event::Delete(before),
        Event::Submit { old: before, new: after },
        Event::Cancel { old: before, new: after },
    ] {
        check(event.operation(), &changes_json(&event));
    }
}

#[test]
fn a_sensitive_field_never_appears_by_name_or_value() {
    every_operation(|operation, changes| {
        let text = changes.to_string();
        for secret in ["api_secret", "s3cret", "pin", "1234", "5678", "0000"] {
            assert!(!text.contains(secret), "{operation:?} wrote {secret}: {text}");
        }
    });
}

#[test]
fn a_personal_value_never_appears_but_its_change_does() {
    every_operation(|operation, changes| {
        let text = changes.to_string();
        for value in ["555-01", "Ann", "Cy", "Bea", "Lopez"] {
            assert!(!text.contains(value), "{operation:?} wrote {value}: {text}");
        }
        let phone = json!({"kind": "personal", "field": "phone"});
        assert!(changes["fields"].as_array().unwrap().contains(&phone), "{operation:?}: {text}");
    });
}

#[test]
fn a_row_holding_only_a_secret_is_still_counted_without_it() {
    let old = values(json!({"title": "T1"}));
    let new = values(json!({"title": "T1", "rows": [{"pin": "0000"}]}));
    let event = Event::Change { old: record("T1", &old), new: record("T1", &new) };
    let expected = json!({"fields": [], "rows": [
        {"table": "rows", "idx": 1, "row": "added", "fields": []},
    ]});
    assert_eq!(changes_json(&event), expected);
}

#[test]
fn a_user_is_audited_without_their_email_or_name() {
    let schema = crate::platform_schema().unwrap();
    let diff = Diff::new(&schema, "user").unwrap();
    let old = values(json!({"email": "ana@example.com", "full_name": "Ana", "enabled": true}));
    let new = values(json!({"email": "ana.r@example.com", "full_name": "Ana", "enabled": false}));
    let event = Event::Change {
        old: record("ana@example.com", &old),
        new: record("ana.r@example.com", &new),
    };
    let expected = json!({
        "fields": [
            {"kind": "personal", "field": "email"},
            {"kind": "value", "field": "enabled", "old": true, "new": false},
            {"kind": "personal", "field": "name"},
        ],
        "rows": [],
    });
    let changes = diff.changes(&event).unwrap();
    assert_eq!(serde_json::to_value(changes).unwrap(), expected);
    assert_eq!(diff.record_name(&event), None);
}

#[test]
fn a_record_named_by_an_open_field_keeps_its_name() {
    let schema = schema();
    let diff = Diff::new(&schema, "thing").unwrap();
    let new = values(json!({"title": "T1"}));
    assert_eq!(diff.record_name(&Event::Create(record("T1", &new))), Some("T1"));
}

#[test]
fn rows_that_are_not_an_array_of_objects_are_refused() {
    let schema = schema();
    let diff = Diff::new(&schema, "thing").unwrap();
    let not_rows = values(json!({"title": "T1", "rows": "x"}));
    assert_eq!(
        diff.changes(&Event::Create(record("T1", &not_rows))),
        Err(AuditError::NotRows { field: "rows".to_owned() })
    );
    let not_a_row = values(json!({"title": "T1", "rows": [{"item": "a"}, 1]}));
    assert_eq!(
        diff.changes(&Event::Create(record("T1", &not_a_row))),
        Err(AuditError::NotARow { field: "rows".to_owned(), idx: 2 })
    );
}

#[test]
fn only_standalone_record_types_of_the_schema_are_diffed() {
    let schema = schema();
    for name in ["thing_row", "nothing"] {
        let refused = Diff::new(&schema, name).map(|_| ());
        assert_eq!(refused, Err(AuditError::UnknownRecordType(name.to_owned())));
    }
}

#[test]
fn changes_survive_a_json_round_trip() {
    let old = values(json!({"title": "T1", "phone": "1", "rows": [{"item": "a"}]}));
    let new = values(json!({"title": "T2", "phone": "2", "rows": [{"item": "b"}, {"qty": 1}]}));
    let event = Event::Change { old: record("T1", &old), new: record("T2", &new) };
    let schema = schema();
    let changes = Diff::new(&schema, "thing").unwrap().changes(&event).unwrap().unwrap();
    let read: Changes = serde_json::from_str(&serde_json::to_string(&changes).unwrap()).unwrap();
    assert_eq!(read, changes);
}

#[test]
fn every_operation_is_stored_by_its_name() {
    let names: Vec<&str> = Operation::ALL.iter().map(|operation| operation.as_str()).collect();
    assert_eq!(names, ["create", "change", "delete", "submit", "cancel"]);
    for operation in Operation::ALL {
        assert_eq!(Operation::parse(operation.as_str()), Some(operation));
    }
    assert_eq!(Operation::parse("update"), None);
}
