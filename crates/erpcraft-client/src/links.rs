// SPDX-License-Identifier: AGPL-3.0-only
//! Link ids through the typed layer (#77). A record carries each link's id next to its name in
//! `_links` (`erpcraft_api::LINKS_KEY`, in the record and in each row), and a write that sends
//! them back links by id, so a body read before a linked record was renamed still names the
//! record it was read with. An untyped [`erpcraft_api::Record`] keeps `_links` as read; a typed
//! struct drops it, unless it has a field for it. So the client remembers the link ids of the
//! last records the typed layer read or wrote, by the version they were read at
//! ([`LinkMemory`]), and a typed write that states that version (`If-Match`) gets them back:
//! a read-modify-write links by id with nothing asked of the caller.
//!
//! A link gets an id only where the body still holds the name it was read under, the record's
//! own link by field and a row's by table field, field and name (rows may be added, removed or
//! moved): at the read, that name was that record's, so it names the record the caller saw. A
//! link changed to another name gets none and is looked up by its name, as before; an entry the
//! body already carries is left as it is.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use erpcraft_api::{LINKS_KEY, Record, RecordVersion};
use serde_json::{Value, json};

/// How many records' link ids the memory keeps, the oldest forgotten first.
const REMEMBERED: usize = 64;

/// The key of the linked record's id in an entry of `_links`.
const ID: &str = "id";

/// The key of the linked record's name in an entry of `_links`.
const NAME: &str = "name";

/// One link as read: the table field of its row (`None` for the record's own), its field, the
/// name it showed and the linked record's id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReadLink {
    table: Option<String>,
    field: String,
    name: String,
    id: i64,
}

/// The links of one record as read, the record's own and its rows', each with its id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LinkIds(Vec<ReadLink>);

impl LinkIds {
    /// The links `record` carries in its `_links` and its rows'.
    pub(crate) fn of(record: &Record) -> Self {
        let mut links = Vec::new();
        collect(record, None, &mut links);
        for (table, value) in record {
            let Value::Array(rows) = value else { continue };
            for row in rows.iter().filter_map(Value::as_object) {
                collect(row, Some(table), &mut links);
            }
        }
        Self(links)
    }

    /// Whether no link with an id was read.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds to `body`, and to each row in it, the entry of every link that still holds the
    /// name it was read under and has no entry yet.
    pub(crate) fn attach(&self, body: &mut Record) {
        self.attach_to(body, None);
        for (table, value) in body.iter_mut() {
            let Value::Array(rows) = value else { continue };
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                self.attach_to(row, Some(table));
            }
        }
    }

    /// Adds the entries of `values` (the record, or a row of table field `table`).
    fn attach_to(&self, values: &mut Record, table: Option<&str>) {
        let sent = values.get(LINKS_KEY).and_then(Value::as_object);
        let has_entry = |field: &str| {
            sent.and_then(|links| links.get(field)).is_some_and(|entry| !entry.is_null())
        };
        let found: Vec<(String, Value)> = values
            .iter()
            .filter(|(field, _)| field.as_str() != LINKS_KEY && !has_entry(field.as_str()))
            .filter_map(|(field, value)| {
                let name = value.as_str()?;
                let link = self.0.iter().find(|link| {
                    link.table.as_deref() == table && link.field == *field && link.name == name
                })?;
                Some((field.clone(), json!({ID: link.id, NAME: link.name})))
            })
            .collect();
        if found.is_empty() {
            return;
        }
        let slot = values.entry(LINKS_KEY).or_insert(Value::Null);
        if !slot.is_object() {
            *slot = Value::Object(Record::new());
        }
        if let Value::Object(links) = slot {
            links.extend(found);
        }
    }
}

/// The links with an id in `values`' `_links` (the record, or a row of table field `table`).
fn collect(values: &Record, table: Option<&str>, links: &mut Vec<ReadLink>) {
    let Some(entries) = values.get(LINKS_KEY).and_then(Value::as_object) else { return };
    for (field, entry) in entries {
        let id = entry.get(ID).and_then(Value::as_i64);
        let name = entry.get(NAME).and_then(Value::as_str);
        if let (Some(id), Some(name)) = (id, name) {
            let table = table.map(str::to_owned);
            links.push(ReadLink { table, field: field.clone(), name: name.to_owned(), id });
        }
    }
}

/// The link ids of the last records read or written through the typed layer, by version.
/// Shared by a client's clones.
#[derive(Debug, Default)]
pub(crate) struct LinkMemory(Mutex<VecDeque<(RecordVersion, LinkIds)>>);

impl LinkMemory {
    /// Keeps the link ids of `record`, read or written at `version`.
    pub(crate) fn remember(&self, version: &RecordVersion, record: &Record) {
        let ids = LinkIds::of(record);
        if ids.is_empty() {
            return;
        }
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|(known, _)| known != version);
        if kept.len() >= REMEMBERED {
            kept.pop_front();
        }
        kept.push_back((version.clone(), ids));
    }

    /// Adds to `body` the link ids of the record read at `version`, if they are kept.
    pub(crate) fn attach(&self, version: &RecordVersion, body: &mut Record) {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, ids)) = kept.iter().find(|(known, _)| known == version) {
            ids.attach(body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(value: Value) -> Record {
        value.as_object().cloned().unwrap()
    }

    /// A job as the server reads it: its company and one row's company, with their ids.
    fn read_job() -> Record {
        record(json!({
            "name": "Brackets", "company": "Test Co", "currency": null,
            "_links": {"company": {"id": 1, "name": "Test Co"}, "currency": null},
            "lines": [{"company": "Other Co", "qty": 1,
                       "_links": {"company": {"id": 2, "name": "Other Co"}}}]
        }))
    }

    fn version(token: &str) -> RecordVersion {
        RecordVersion::new(token).unwrap()
    }

    #[test]
    fn a_body_as_read_gets_back_every_links_id() {
        let mut sent = record(json!({
            "name": "Brackets", "company": "Test Co", "currency": null,
            "lines": [{"company": "Other Co", "qty": 1}]
        }));
        LinkIds::of(&read_job()).attach(&mut sent);
        assert_eq!(sent["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
        assert_eq!(sent["lines"][0]["_links"], json!({"company": {"id": 2, "name": "Other Co"}}));
    }

    #[test]
    fn a_link_changed_since_the_read_gets_no_id() {
        let mut sent = record(json!({"company": "Someone Else"}));
        LinkIds::of(&read_job()).attach(&mut sent);
        assert_eq!(sent.get(LINKS_KEY), None);
    }

    #[test]
    fn a_row_moved_or_added_still_matches_by_name_and_no_other() {
        let mut sent = record(json!({"lines": [
            {"company": "Test Co", "qty": 5}, {"company": "Other Co", "qty": 1}
        ]}));
        LinkIds::of(&read_job()).attach(&mut sent);
        // Test Co was read on the record, not in a row: a row naming it gets no id.
        assert_eq!(sent["lines"][0].get(LINKS_KEY), None);
        assert_eq!(sent["lines"][1]["_links"], json!({"company": {"id": 2, "name": "Other Co"}}));
    }

    #[test]
    fn an_entry_the_body_carries_is_left_as_it_is() {
        let mut sent = record(json!({"company": "Test Co", "_links": {"company": {"id": 9}}}));
        LinkIds::of(&read_job()).attach(&mut sent);
        assert_eq!(sent["_links"], json!({"company": {"id": 9}}));
    }

    #[test]
    fn the_memory_gives_ids_back_only_for_the_version_read() {
        let memory = LinkMemory::default();
        memory.remember(&version("7.1"), &read_job());
        let mut other = record(json!({"company": "Test Co"}));
        memory.attach(&version("7.2"), &mut other);
        assert_eq!(other.get(LINKS_KEY), None);
        let mut same = record(json!({"company": "Test Co"}));
        memory.attach(&version("7.1"), &mut same);
        assert_eq!(same["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
    }

    #[test]
    fn the_memory_forgets_the_oldest_past_its_size() {
        let memory = LinkMemory::default();
        for token in 0..=REMEMBERED {
            memory.remember(&version(&format!("7.{token}")), &read_job());
        }
        let mut oldest = record(json!({"company": "Test Co"}));
        memory.attach(&version("7.0"), &mut oldest);
        assert_eq!(oldest.get(LINKS_KEY), None);
        let mut newest = record(json!({"company": "Test Co"}));
        memory.attach(&version(&format!("7.{REMEMBERED}")), &mut newest);
        assert!(newest.contains_key(LINKS_KEY));
    }
}
