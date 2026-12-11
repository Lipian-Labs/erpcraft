// SPDX-License-Identifier: AGPL-3.0-only
//! A page's contents menu as its record carries it (`record.rs`): a title and entries, each
//! with the entries under it. The labels are plain text; the docs site escapes them.

use serde_json::{Value, json};

/// One entry of the contents menu.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Entry {
    /// Where the entry goes, relative to the page.
    pub(super) href: String,
    /// The chapter's or theorem's number, if it has one.
    pub(super) number: Option<String>,
    /// Its label, as plain text.
    pub(super) label: String,
    /// Whether it goes to the page being read.
    pub(super) is_current: bool,
    /// The entries under it.
    pub(super) children: Vec<Entry>,
}

impl Entry {
    /// An entry with no number and no entries under it, not the current page.
    pub(super) fn link(href: impl Into<String>, label: impl Into<String>) -> Self {
        Self { href: href.into(), label: label.into(), ..Self::default() }
    }

    /// The entry as the docs site reads it (`docs/site/src/data/records.ts`, `Entry`).
    pub(super) fn to_json(&self) -> Value {
        let children: Vec<Value> = self.children.iter().map(Self::to_json).collect();
        json!({
            "href": self.href,
            "number": self.number,
            "label": self.label,
            "current": self.is_current,
            "children": children,
        })
    }
}

/// A page's contents menu.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Contents {
    /// Its title: "Blueprint", "On this page".
    pub(super) title: &'static str,
    pub(super) entries: Vec<Entry>,
}

impl Contents {
    /// The menu as the docs site reads it.
    pub(super) fn to_json(&self) -> Value {
        let entries: Vec<Value> = self.entries.iter().map(Entry::to_json).collect();
        json!({ "title": self.title, "entries": entries })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_carries_its_number_and_the_entries_under_it() {
        let entry = Entry {
            href: "sect0001.html".to_owned(),
            number: Some("1".to_owned()),
            label: "Journal <balance>".to_owned(),
            is_current: true,
            children: vec![Entry::link("#thm:balance", "Balance")],
        };
        let contents = Contents { title: "Blueprint", entries: vec![entry] };
        let expected = json!({
            "title": "Blueprint",
            "entries": [{
                "href": "sect0001.html",
                "number": "1",
                "label": "Journal <balance>",
                "current": true,
                "children": [{
                    "href": "#thm:balance",
                    "number": null,
                    "label": "Balance",
                    "current": false,
                    "children": [],
                }],
            }],
        });
        assert_eq!(contents.to_json(), expected);
    }
}
