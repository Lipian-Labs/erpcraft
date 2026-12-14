// SPDX-License-Identifier: AGPL-3.0-only
//! A body's `_links` (`erpcraft_api::LINKS_KEY`), in the record and in each of its rows: per link
//! field, the id the caller read the link with and, as a read gives it, the name it showed then
//! (#77). Checked for shape here, with no I/O; the id becomes the link's target in
//! `store::links`, after the same checks a name gets.
//!
//! An entry is used for a link field that holds a name, when the entry carries no name or the
//! name the field holds: a body sent back as it was read links to the records it was read with,
//! even after one was renamed and its old name given to another. An entry whose name is not the
//! field's means the caller changed the link since the read (a form that edits the field and
//! sends the rest back as read), so the field's name is looked up as without the entry. An empty
//! field empties the link whatever the entry says. Whether an id that passes here is then used
//! is `store::links`' to decide: only one the stored record holds there, or one whose record is
//! called what the field says.

use std::collections::HashMap;

use erpcraft_api::{ErrorDetail, LINKS_KEY, Record};
use serde_json::Value;

use super::check::detail;
use super::value::Checked;
use crate::shape::{Column, ColumnKind};

/// The key of the linked record's id in an entry.
const ID: &str = "id";

/// The key of the linked record's name, as read, in an entry.
const NAME: &str = "name";

/// The issue of a `_links` that is not an object.
const NOT_AN_OBJECT: &str = "must be an object keyed by link field";

/// The issue of an entry for a key that is no link field.
const NOT_A_LINK: &str = "is not a link field of this record type";

/// The issue of an entry of the wrong shape.
const BAD_ENTRY: &str = "must be null or an object with the linked record's id and name";

/// One entry of `_links`: the id a link field was read with, and the name it showed then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SentLink {
    /// The linked record's id.
    id: i64,
    /// Its name as the caller read it; `None` when the entry carries none.
    name: Option<String>,
}

/// The entries of `_links` in `values` (a body or one of its rows) for the link fields among
/// `columns`, keyed by field; a problem is reported as `prefix` followed by `_links.<field>`.
pub(crate) fn sent_links(
    columns: &[Column<'_>],
    (values, prefix): (&Record, &str),
    details: &mut Vec<ErrorDetail>,
) -> HashMap<String, SentLink> {
    let mut sent = HashMap::new();
    let entries = match values.get(LINKS_KEY) {
        None | Some(Value::Null) => return sent,
        Some(Value::Object(entries)) => entries,
        Some(_) => {
            details.push(detail(&format!("{prefix}{LINKS_KEY}"), NOT_AN_OBJECT));
            return sent;
        }
    };
    for (field, entry) in entries {
        let path = format!("{prefix}{LINKS_KEY}.{field}");
        if !is_link(columns, field) {
            details.push(detail(&path, NOT_A_LINK));
            continue;
        }
        match entry_of(entry) {
            Ok(Some(link)) => {
                sent.insert(field.clone(), link);
            }
            Ok(None) => {}
            Err(issue) => details.push(detail(&path, issue)),
        }
    }
    sent
}

/// `checked`, a link field's value, named by its id when `sent` applies to it: the field holds
/// a name, and the entry carries no name or that one. Any other value is returned as it is.
pub(crate) fn prefer_id(checked: Checked, sent: Option<&SentLink>) -> Checked {
    match (checked, sent) {
        (Checked::Link(Some(name)), Some(link))
            if link.name.as_ref().is_none_or(|read| *read == name) =>
        {
            Checked::LinkById { id: link.id, name }
        }
        (other, _) => other,
    }
}

/// `true` when `field` is a link field among `columns`.
fn is_link(columns: &[Column<'_>], field: &str) -> bool {
    columns
        .iter()
        .any(|column| column.field.name == field && matches!(column.kind, ColumnKind::Link(_)))
}

/// One entry: `null` (no id), or an object holding a whole-number `id` and, optionally, a
/// `name` (a string, or `null` for none), and nothing else.
fn entry_of(entry: &Value) -> Result<Option<SentLink>, &'static str> {
    let fields = match entry {
        Value::Null => return Ok(None),
        Value::Object(fields) => fields,
        _ => return Err(BAD_ENTRY),
    };
    if fields.keys().any(|key| key != ID && key != NAME) {
        return Err(BAD_ENTRY);
    }
    let id = fields.get(ID).and_then(Value::as_i64).ok_or(BAD_ENTRY)?;
    let name = match fields.get(NAME) {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return Err(BAD_ENTRY),
    };
    Ok(Some(SentLink { id, name }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shape::Shape;
    use crate::shape::tests::sample_schema;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    /// The entries `_links` in `body` gives an order (sample schema), and the problems found.
    fn sent(body: Value) -> (HashMap<String, SentLink>, Vec<ErrorDetail>) {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let mut details = Vec::new();
        let found = sent_links(&shape.columns, (&record(body), ""), &mut details);
        (found, details)
    }

    fn link(id: i64, name: Option<&str>) -> SentLink {
        SentLink { id, name: name.map(str::to_owned) }
    }

    #[test]
    fn entries_as_a_read_gives_them_are_taken_and_null_ones_skipped() {
        let (found, details) = sent(json!({
            "_links": {"party": {"id": 4, "name": "Acme"}, "currency": null}
        }));
        assert!(details.is_empty(), "{details:?}");
        assert_eq!(found.get("party"), Some(&link(4, Some("Acme"))));
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn an_entry_may_carry_the_id_alone() {
        let (found, details) = sent(json!({"_links": {"party": {"id": 4}}}));
        assert!(details.is_empty(), "{details:?}");
        assert_eq!(found.get("party"), Some(&link(4, None)));
    }

    #[test]
    fn entries_of_the_wrong_shape_or_for_no_link_field_are_named() {
        let (found, details) = sent(json!({"_links": {
            "code": {"id": 1}, "party": {"id": "4"}, "currency": {"id": 2, "extra": true}
        }}));
        assert!(found.is_empty());
        let mut fields: Vec<&str> = details.iter().map(|detail| detail.field.as_str()).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["_links.code", "_links.currency", "_links.party"]);
        let (_, details) = sent(json!({"_links": [1]}));
        assert_eq!(details, [detail("_links", NOT_AN_OBJECT)]);
    }

    #[test]
    fn an_entry_with_the_fields_name_or_none_names_the_link_by_id() {
        let acme = Checked::Link(Some("Acme".to_owned()));
        let by_id = Checked::LinkById { id: 4, name: "Acme".to_owned() };
        assert_eq!(prefer_id(acme.clone(), Some(&link(4, Some("Acme")))), by_id);
        let renamed = Checked::Link(Some("Old Acme".to_owned()));
        let by_id_old = Checked::LinkById { id: 4, name: "Old Acme".to_owned() };
        assert_eq!(prefer_id(renamed, Some(&link(4, None))), by_id_old);
        assert_eq!(prefer_id(acme.clone(), None), acme);
    }

    #[test]
    fn an_entry_read_under_another_name_leaves_the_link_to_its_name() {
        let edited = Checked::Link(Some("Other".to_owned()));
        assert_eq!(prefer_id(edited.clone(), Some(&link(4, Some("Acme")))), edited);
    }

    #[test]
    fn an_empty_link_stays_empty_whatever_the_entry() {
        assert_eq!(prefer_id(Checked::Link(None), Some(&link(4, None))), Checked::Link(None));
    }
}
