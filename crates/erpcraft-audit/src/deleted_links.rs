// SPDX-License-Identifier: AGPL-3.0-only
//! What a deleted record linked to, by id (#49): the audit row's `link_ids`, so the change feed
//! can decide who may see the delete after the record is gone (erpcraft-server's
//! `changes/deleted.rs`), with the record's id, as the permission check decides on a stored
//! record (its id and its links' ids, `erpcraft_core::permissions::RecordFacts`).
//!
//! - **Only for a delete.** Every other operation leaves the record in its table, where the
//!   check reads it; the column is NULL for them (and for every row written before it existed).
//! - **From the record as the store read it** before the delete, whose `_links` holds each link
//!   field's id (`null` when empty). The changes keep links by name, and a name can pass to
//!   another record later, so the ids are taken here, at the delete, not looked up afterwards.
//! - **No personal or sensitive link**: the audit log keeps neither kind's value, and an id is
//!   no better. A link field `_links` does not name is left out too. The feed's check then
//!   refuses a user restricted on such a link rather than guess; one who is not restricted on it
//!   is not asked about it.
//! - Written as a JSON object (`{"country": 3, "parent_company": null}`), even when the record
//!   type has no link field (`{}`), so the feed can tell "nothing to restrict on" from a row
//!   written before the column existed.

use erpcraft_core::audit::Event;
use erpcraft_meta::{FieldKind, RecordType};
use serde_json::{Map, Value};

/// The key of a record's link ids, as erpcraft-records reads it (`erpcraft_api::LINKS_KEY`; this
/// crate does not depend on erpcraft-api).
const LINKS_KEY: &str = "_links";

/// The key of a linked record's id in an entry of `_links`.
const ID_KEY: &str = "id";

/// The `link_ids` of `event` on a record of `record_type`, as JSON text: for a delete, each
/// open link field with the id it held (`null` when empty); `None` for every other operation.
pub(crate) fn deleted_link_ids(record_type: &RecordType, event: &Event<'_>) -> Option<String> {
    let Event::Delete(old) = event else { return None };
    let links = match old.values.get(LINKS_KEY) {
        Some(Value::Object(links)) => Some(links),
        _ => None,
    };
    let mut ids = Map::new();
    for field in record_type.fields() {
        let is_link = matches!(field.kind, FieldKind::Link { .. });
        if !is_link || field.personal || field.sensitive {
            continue;
        }
        if let Some(id) = links.and_then(|links| link_id(links.get(&field.name))) {
            ids.insert(field.name.clone(), id);
        }
    }
    Some(Value::Object(ids).to_string())
}

/// A link's id from its entry in `_links`: the id, `null` for an empty link, or `None` when the
/// entry is missing or holds no whole-number id.
fn link_id(entry: Option<&Value>) -> Option<Value> {
    match entry? {
        Value::Null => Some(Value::Null),
        Value::Object(entry) => entry.get(ID_KEY).and_then(Value::as_i64).map(Value::from),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_core::audit::{Record, Values};
    use erpcraft_meta::{Field, NamingRule};
    use serde_json::json;

    use super::*;

    fn order() -> RecordType {
        RecordType::standalone("order", "Order", NamingRule::Custom).section(
            None,
            vec![
                Field::data("title", "Title"),
                Field::link("company", "Company", "company"),
                Field::link("parent", "Parent", "order"),
                Field::link("contact", "Contact", "user").personal(),
                Field::link("signer", "Signer", "user").sensitive(),
                Field::link("country", "Country", "country"),
            ],
        )
    }

    fn values(value: Value) -> Values {
        let Value::Object(values) = value else { panic!("an object") };
        values
    }

    fn ids_of(event: &Event<'_>) -> Option<Value> {
        deleted_link_ids(&order(), event).map(|text| serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn a_delete_keeps_each_open_links_id_and_null_for_an_empty_one() {
        let old = values(json!({
            "title": "T1", "company": "Test Co", "contact": "ann@example.com",
            "_links": {
                "company": {"id": 1, "name": "Test Co"}, "parent": null,
                "contact": {"id": 9, "name": "ann@example.com"}, "signer": {"id": 8, "name": "x"}
            }
        }));
        let delete = Event::Delete(Record { name: "T1", values: &old });
        // The country is not in `_links`: left out, not guessed.
        assert_eq!(ids_of(&delete), Some(json!({"company": 1, "parent": null})));
    }

    #[test]
    fn a_delete_without_links_is_an_empty_object_and_other_operations_keep_none() {
        let old = values(json!({"title": "T1"}));
        let record = Record { name: "T1", values: &old };
        assert_eq!(ids_of(&Event::Delete(record)), Some(json!({})));
        assert_eq!(ids_of(&Event::Create(record)), None);
        assert_eq!(ids_of(&Event::Change { old: record, new: record }), None);
    }

    #[test]
    fn an_entry_without_a_whole_number_id_is_left_out() {
        let old = values(json!({"_links": {"company": {"id": "1"}, "parent": {"name": "x"}}}));
        let delete = Event::Delete(Record { name: "T1", values: &old });
        assert_eq!(ids_of(&delete), Some(json!({})));
    }
}
