// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/version/version.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`Changes`]: what one operation changed in a record, the audit row's `changes` column.
//!
//! Frappe's `get_diff` gives `changed` (field, old, new), `added` and `removed` (table field and
//! the whole row) and `row_changed` (table field, position, row name, the row's changed fields).
//! ERPCraft keeps the same facts in typed form, as JSON:
//!
//! ```json
//! {"fields": [{"kind": "value", "field": "title", "old": "A", "new": "B"},
//!             {"kind": "personal", "field": "email"}],
//!  "rows":   [{"table": "items", "idx": 2, "row": "added",
//!              "fields": [{"kind": "value", "field": "qty", "old": null, "new": 3}]}]}
//! ```
//!
//! - A row is named by its position `idx` (from 1), the key of ERPCraft's child tables: rows have
//!   no name of their own, so rows are matched by position, where Frappe matches them by name.
//! - An added or removed row lists its fields that hold a value, as changes from or to `null`,
//!   rather than Frappe's whole row, so a row goes through the same sensitive and personal rules
//!   as the record's own fields.
//! - A row is kept under [`super::MAX_CHANGES_BYTES`] (`super::size`): past it, values give way
//!   to `{"kind": "omitted", "field": ...}`, largest first, and if that is not enough the row
//!   changes of whole tables give way to their names in `omitted_rows`. The names of the record's
//!   own fields that changed always stay. Frappe keeps a version whatever its size.
//! - Frappe also stores `data_import` and `updater_reference`; ERPCraft has neither yet.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Everything one operation changed in a record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// The record's own fields that changed, and its name if it changed, in form order (the
    /// name last).
    #[serde(default)]
    pub fields: Vec<FieldChange>,
    /// The child-table rows added, removed or changed, table by table in form order, then by
    /// position.
    #[serde(default)]
    pub rows: Vec<RowChange>,
    /// The table fields whose row changes were left out because the row would have passed
    /// [`super::MAX_CHANGES_BYTES`] even with every value left out (`super::size`), in form
    /// order: their rows changed, which ones and how is not kept. Absent from the JSON when
    /// empty, as in every row written before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omitted_rows: Vec<String>,
}

impl Changes {
    /// `true` when nothing changed.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.rows.is_empty() && self.omitted_rows.is_empty()
    }
}

/// One field that changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldChange {
    /// An ordinary field, with its values before and after (`null` for no value).
    Value {
        /// The field's name.
        field: String,
        /// The value before.
        old: Value,
        /// The value after.
        new: Value,
    },
    /// A personal field: that it changed, never what it held.
    Personal {
        /// The field's name.
        field: String,
    },
    /// A field whose values were left out for size: it changed, but keeping its old and new
    /// values would have passed [`super::MAX_CHANGES_BYTES`] (`super::size`). Not "empty": what
    /// it held is simply not in the log.
    Omitted {
        /// The field's name.
        field: String,
    },
}

impl FieldChange {
    /// The name of the field that changed.
    pub fn field(&self) -> &str {
        match self {
            Self::Value { field, .. } | Self::Personal { field } | Self::Omitted { field } => field,
        }
    }
}

/// What happened to a child-table row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    /// A new row at this position.
    Added,
    /// The row at this position is gone.
    Removed,
    /// The row at this position holds other values.
    Changed,
}

/// One child-table row that was added, removed or changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowChange {
    /// The table field holding the row.
    pub table: String,
    /// The row's position, from 1.
    pub idx: u32,
    /// What happened to it.
    pub row: RowKind,
    /// Its fields that changed (for an added or removed row, those that hold a value).
    pub fields: Vec<FieldChange>,
}
