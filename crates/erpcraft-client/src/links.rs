// SPDX-License-Identifier: AGPL-3.0-only
//! Link ids through the typed layer (#77). A record carries each link's id next to its name in
//! `_links` (`erpcraft_api::LINKS_KEY`, in the record and in each row), and a write that sends
//! them back links by id, so a body read before a linked record was renamed still names the
//! record it was read with. An untyped [`erpcraft_api::Record`] keeps `_links` as read; a typed
//! struct drops it, unless it has a field for it. So the client remembers the link ids of the
//! last records the typed layer read or wrote, by their record type and the version they were
//! read at ([`LinkMemory`]), and a typed write that states that version (`If-Match`) gets them
//! back: a read-modify-write links by id with nothing asked of the caller. The record type is
//! part of the key because a version does not name it: two record types can each hold a record
//! with the same id changed in the same transaction. A record read again at the same version
//! keeps what the earlier read gave as well: a linked record renamed in between shows a new
//! name, and a body from the earlier read still holds the old one. Where two reads at one
//! version gave different ids for the same place and name (linked records that exchanged
//! names), the client cannot tell which read a body came from, and looking the link up by its
//! name could silently link to the other record (#93). So the place and name stay remembered
//! without an id, and a typed write that would send that link is refused before anything is
//! sent ([`ClientError::AmbiguousLink`], naming the field). That holds while the client
//! remembers the version: the record changing (a new version) or an untyped write, whose
//! [`erpcraft_api::Record`] carries its own `_links`, is the way on.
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

use crate::error::ClientError;

/// How many records' link ids the memory keeps, the oldest forgotten first.
const REMEMBERED: usize = 64;

/// The key of the linked record's id in an entry of `_links`.
const ID: &str = "id";

/// The key of the linked record's name in an entry of `_links`.
const NAME: &str = "name";

/// One link as read: the table field of its row (`None` for the record's own), its field, the
/// name it showed and the linked record's id; no id once two reads at one version gave
/// different ones for this place and name, which then refuses a typed write sending it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReadLink {
    table: Option<String>,
    field: String,
    name: String,
    id: Option<i64>,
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

    /// Adds the links of `later`, a read of the same record at the same version, keeping the
    /// ones already here. A place and name both reads gave different ids for loses its id: a
    /// body could be from either read, so a write sending it is refused ([`LinkIds::attach`]).
    fn merge(&mut self, later: Self) {
        for link in later.0 {
            let mut is_known = false;
            for known in self.0.iter_mut().filter(|known| known.is_at(&link)) {
                is_known = true;
                if known.id != link.id {
                    known.id = None;
                }
            }
            if !is_known {
                self.0.push(link);
            }
        }
    }

    /// Adds to `body`, and to each row in it, the entry of every link that still holds the
    /// name it was read under and has no entry yet.
    ///
    /// # Errors
    /// [`ClientError::AmbiguousLink`] for the first such link that has no single id (two reads
    /// at the version gave different ones); `body` may then hold some entries already, and is
    /// not to be sent.
    pub(crate) fn attach(&self, body: &mut Record) -> Result<(), ClientError> {
        self.attach_to(body, None)?;
        for (table, value) in body.iter_mut() {
            let Value::Array(rows) = value else { continue };
            for (index, row) in rows.iter_mut().enumerate() {
                if let Some(row) = row.as_object_mut() {
                    self.attach_to(row, Some(RowAt { table: table.as_str(), index }))?;
                }
            }
        }
        Ok(())
    }

    /// Adds the entries of `values`: the record (`row` is `None`), or the row `row`.
    fn attach_to(&self, values: &mut Record, row: Option<RowAt<'_>>) -> Result<(), ClientError> {
        let table = row.map(|row| row.table);
        let mut found = Vec::new();
        for (field, value) in values.iter() {
            if field == LINKS_KEY || has_entry(values, field) {
                continue;
            }
            let Some(name) = value.as_str() else { continue };
            let Some(link) = self.0.iter().find(|link| link.matches(table, field, name)) else {
                continue;
            };
            let Some(id) = link.id else {
                return Err(ClientError::AmbiguousLink { field: field_path(row, field) });
            };
            found.push((field.clone(), json!({ID: id, NAME: link.name})));
        }
        add_entries(values, found);
        Ok(())
    }
}

impl ReadLink {
    /// Whether `other` is a link at the same place under the same name.
    fn is_at(&self, other: &Self) -> bool {
        self.table == other.table && self.field == other.field && self.name == other.name
    }

    /// Whether this link is at `field` of the record (`table` is `None`) or of a row of table
    /// field `table`, under `name`.
    fn matches(&self, table: Option<&str>, field: &str, name: &str) -> bool {
        self.table.as_deref() == table && self.field == field && self.name == name
    }
}

/// A row of a body: its table field and its index there.
#[derive(Debug, Clone, Copy)]
struct RowAt<'a> {
    table: &'a str,
    index: usize,
}

/// `field`'s path as the server names fields at fault: `company` on the record, `lines[0].company`
/// in a row.
fn field_path(row: Option<RowAt<'_>>, field: &str) -> String {
    match row {
        Some(RowAt { table, index }) => format!("{table}[{index}].{field}"),
        None => field.to_owned(),
    }
}

/// Whether `values` already carries a `_links` entry for `field`.
fn has_entry(values: &Record, field: &str) -> bool {
    let sent = values.get(LINKS_KEY).and_then(Value::as_object);
    sent.and_then(|links| links.get(field)).is_some_and(|entry| !entry.is_null())
}

/// Adds `found`, each field's `_links` entry, to `values`' `_links`.
fn add_entries(values: &mut Record, found: Vec<(String, Value)>) {
    if found.is_empty() {
        return;
    }
    // A `_links` the caller sent that is no object is left as it is, for the server to refuse.
    let slot = values.entry(LINKS_KEY).or_insert(Value::Null);
    if slot.is_null() {
        *slot = Value::Object(Record::new());
    }
    if let Value::Object(links) = slot {
        links.extend(found);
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
            let id = Some(id);
            links.push(ReadLink { table, field: field.clone(), name: name.to_owned(), id });
        }
    }
}

/// Which read a record's link ids belong to: its record type's path and the version it was
/// read at. A version alone does not name the record type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReadAt<'a> {
    /// The record type's path, as the typed layer names it.
    pub(crate) path: &'a str,
    /// The version the record was read or written at.
    pub(crate) version: &'a RecordVersion,
}

/// One remembered record: its record type's path, its version and its links.
#[derive(Debug)]
struct Remembered {
    path: String,
    version: RecordVersion,
    ids: LinkIds,
}

impl Remembered {
    fn is_at(&self, read: ReadAt<'_>) -> bool {
        self.path == read.path && self.version == *read.version
    }
}

/// The link ids of the last records read or written through the typed layer, by record type
/// and version. Shared by a client's clones.
#[derive(Debug, Default)]
pub(crate) struct LinkMemory(Mutex<VecDeque<Remembered>>);

impl LinkMemory {
    /// Keeps the link ids of `record`, read or written at `read`, next to those an earlier
    /// read at the same version gave.
    pub(crate) fn remember(&self, read: ReadAt<'_>, record: &Record) {
        let mut ids = LinkIds::of(record);
        if ids.is_empty() {
            return;
        }
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let earlier = kept.iter().position(|known| known.is_at(read));
        if let Some(mut earlier) = earlier.and_then(|index| kept.remove(index)) {
            earlier.ids.merge(ids);
            ids = earlier.ids;
        }
        if kept.len() >= REMEMBERED {
            kept.pop_front();
        }
        kept.push_back(Remembered {
            path: read.path.to_owned(),
            version: read.version.clone(),
            ids,
        });
    }

    /// Adds to `body` the link ids of the record read at `read`, if they are kept.
    ///
    /// # Errors
    /// [`ClientError::AmbiguousLink`] when a link `body` would send has no single id: the
    /// write is not to be sent.
    pub(crate) fn attach(&self, read: ReadAt<'_>, body: &mut Record) -> Result<(), ClientError> {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.iter().find(|known| known.is_at(read)) {
            Some(known) => known.ids.attach(body),
            None => Ok(()),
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

    /// A read of a `jobs` record at `version`.
    fn job_at(version: &RecordVersion) -> ReadAt<'_> {
        ReadAt { path: "jobs", version }
    }

    #[test]
    fn a_body_as_read_gets_back_every_links_id() {
        let mut sent = record(json!({
            "name": "Brackets", "company": "Test Co", "currency": null,
            "lines": [{"company": "Other Co", "qty": 1}]
        }));
        LinkIds::of(&read_job()).attach(&mut sent).unwrap();
        assert_eq!(sent["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
        assert_eq!(sent["lines"][0]["_links"], json!({"company": {"id": 2, "name": "Other Co"}}));
    }

    #[test]
    fn a_link_changed_since_the_read_gets_no_id() {
        let mut sent = record(json!({"company": "Someone Else"}));
        LinkIds::of(&read_job()).attach(&mut sent).unwrap();
        assert_eq!(sent.get(LINKS_KEY), None);
    }

    #[test]
    fn a_row_moved_or_added_still_matches_by_name_and_no_other() {
        let mut sent = record(json!({"lines": [
            {"company": "Test Co", "qty": 5}, {"company": "Other Co", "qty": 1}
        ]}));
        LinkIds::of(&read_job()).attach(&mut sent).unwrap();
        // Test Co was read on the record, not in a row: a row naming it gets no id.
        assert_eq!(sent["lines"][0].get(LINKS_KEY), None);
        assert_eq!(sent["lines"][1]["_links"], json!({"company": {"id": 2, "name": "Other Co"}}));
    }

    #[test]
    fn an_entry_the_body_carries_is_left_as_it_is() {
        let mut sent = record(json!({"company": "Test Co", "_links": {"company": {"id": 9}}}));
        LinkIds::of(&read_job()).attach(&mut sent).unwrap();
        assert_eq!(sent["_links"], json!({"company": {"id": 9}}));
    }

    #[test]
    fn the_memory_gives_ids_back_only_for_the_version_read() {
        let memory = LinkMemory::default();
        memory.remember(job_at(&version("7.1")), &read_job());
        let mut other = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&version("7.2")), &mut other).unwrap();
        assert_eq!(other.get(LINKS_KEY), None);
        let mut same = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&version("7.1")), &mut same).unwrap();
        assert_eq!(same["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
    }

    #[test]
    fn another_record_types_record_at_the_same_version_gets_no_ids() {
        let memory = LinkMemory::default();
        let shared = version("7.1");
        memory.remember(job_at(&shared), &read_job());
        let mut other = record(json!({"company": "Test Co"}));
        memory.attach(ReadAt { path: "orders", version: &shared }, &mut other).unwrap();
        assert_eq!(other.get(LINKS_KEY), None);
    }

    #[test]
    fn a_second_record_type_at_the_same_version_does_not_replace_the_first() {
        let memory = LinkMemory::default();
        let shared = version("7.1");
        memory.remember(job_at(&shared), &read_job());
        let order = record(json!({
            "company": "Test Co", "_links": {"company": {"id": 40, "name": "Test Co"}}
        }));
        memory.remember(ReadAt { path: "orders", version: &shared }, &order);
        let mut job = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&shared), &mut job).unwrap();
        assert_eq!(job["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
    }

    #[test]
    fn a_body_from_an_earlier_read_keeps_its_id_after_a_read_under_a_new_name() {
        let memory = LinkMemory::default();
        let unchanged = version("7.1");
        memory.remember(job_at(&unchanged), &read_job());
        // Company 1 was renamed; the job's own version did not move.
        let renamed = record(json!({
            "name": "Brackets", "company": "Renamed Co",
            "_links": {"company": {"id": 1, "name": "Renamed Co"}}
        }));
        memory.remember(job_at(&unchanged), &renamed);
        let mut earlier = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&unchanged), &mut earlier).unwrap();
        assert_eq!(earlier["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
        let mut later = record(json!({"company": "Renamed Co"}));
        memory.attach(job_at(&unchanged), &mut later).unwrap();
        assert_eq!(later["_links"], json!({"company": {"id": 1, "name": "Renamed Co"}}));
    }

    #[test]
    fn a_name_two_reads_at_one_version_gave_different_ids_for_refuses_the_write() {
        let memory = LinkMemory::default();
        let unchanged = version("7.1");
        let first = record(json!({"lines": [
            {"company": "A", "_links": {"company": {"id": 1, "name": "A"}}},
            {"company": "B", "_links": {"company": {"id": 2, "name": "B"}}}
        ]}));
        // Companies 1 and 2 exchanged names; the job's own version did not move.
        let second = record(json!({"lines": [
            {"company": "B", "_links": {"company": {"id": 1, "name": "B"}}},
            {"company": "A", "_links": {"company": {"id": 2, "name": "A"}}}
        ]}));
        memory.remember(job_at(&unchanged), &first);
        memory.remember(job_at(&unchanged), &second);
        let mut sent = record(json!({"lines": [{"company": "B"}, {"company": "A"}]}));
        let refused = memory.attach(job_at(&unchanged), &mut sent).unwrap_err();
        let ClientError::AmbiguousLink { field } = &refused else { panic!("{refused:?}") };
        assert_eq!(field, "lines[0].company");
    }

    #[test]
    fn a_link_changed_away_from_an_ambiguous_name_is_still_sent_by_name() {
        let memory = LinkMemory::default();
        let unchanged = version("7.1");
        let first = record(json!({"company": "A", "_links": {"company": {"id": 1, "name": "A"}}}));
        let second = record(json!({"company": "A", "_links": {"company": {"id": 2, "name": "A"}}}));
        memory.remember(job_at(&unchanged), &first);
        memory.remember(job_at(&unchanged), &second);
        let mut sent = record(json!({"company": "C"}));
        memory.attach(job_at(&unchanged), &mut sent).unwrap();
        assert_eq!(sent.get(LINKS_KEY), None);
        let mut carried = record(json!({"company": "A", "_links": {"company": {"id": 1}}}));
        memory.attach(job_at(&unchanged), &mut carried).unwrap();
        assert_eq!(carried["_links"], json!({"company": {"id": 1}}));
    }

    #[test]
    fn a_links_value_that_is_no_object_is_sent_as_it_is() {
        let mut sent = record(json!({"company": "Test Co", "_links": "nonsense"}));
        LinkIds::of(&read_job()).attach(&mut sent).unwrap();
        assert_eq!(sent["_links"], json!("nonsense"));
    }

    #[test]
    fn the_memory_forgets_the_oldest_past_its_size() {
        let memory = LinkMemory::default();
        for token in 0..=REMEMBERED {
            memory.remember(job_at(&version(&format!("7.{token}"))), &read_job());
        }
        let mut oldest = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&version("7.0")), &mut oldest).unwrap();
        assert_eq!(oldest.get(LINKS_KEY), None);
        let mut newest = record(json!({"company": "Test Co"}));
        memory.attach(job_at(&version(&format!("7.{REMEMBERED}"))), &mut newest).unwrap();
        assert!(newest.contains_key(LINKS_KEY));
    }
}
