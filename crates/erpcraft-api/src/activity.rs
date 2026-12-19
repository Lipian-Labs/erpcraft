// SPDX-License-Identifier: AGPL-3.0-only
//! What one user did: their rows of the audit log across records, as two routes send them,
//! `GET /api/v1/users/{name}/activity` and `GET /api/v1/users/by-id/{id}/activity`; newest first,
//! a page at a time ([`crate::ListQuery`]: `cursor` and `limit`, no filters). Only the rows of
//! records the caller may read now are sent, and a page is full whenever that many such rows
//! exist; `meta.has_more` is `true` when an older page may hold more (it can then come back
//! empty).

use serde::{Deserialize, Serialize};

use crate::history::HistoryEntry;

/// The last segment of a user's activity path, after the user's own path.
pub const ACTIVITY_SEGMENT: &str = "activity";

/// One row of a user's activity: the record it is about, then the row as a record's history
/// sends it (its fields at the same level).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    /// The record's record type, by its name in the schema (`company`), as the record type
    /// descriptions name it.
    pub record_type: String,
    /// The record's id (a single record type's rows carry the tenant's id).
    pub record_id: i64,
    /// The row.
    #[serde(flatten)]
    pub entry: HistoryEntry,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{HistoryActor, Operation};

    #[test]
    fn an_entry_is_a_history_entry_with_its_record_beside_it() {
        let entry = ActivityEntry {
            record_type: "company".to_owned(),
            record_id: 4,
            entry: HistoryEntry {
                id: 12,
                record_name: Some("Acme".to_owned()),
                operation: Operation::Change,
                actor: HistoryActor::User { user_id: 3 },
                agent_key_id: None,
                at: "2026-12-11T10:00:00Z".to_owned(),
                changes: json!({"fields": [], "rows": []}),
                hidden: Vec::new(),
            },
        };
        let value = serde_json::to_value(&entry).unwrap();
        assert_eq!(
            value,
            json!({
                "record_type": "company",
                "record_id": 4,
                "id": 12,
                "record_name": "Acme",
                "operation": "change",
                "actor": {"kind": "user", "user_id": 3},
                "agent_key_id": null,
                "at": "2026-12-11T10:00:00Z",
                "changes": {"fields": [], "rows": []},
                "hidden": []
            })
        );
        assert_eq!(serde_json::from_value::<ActivityEntry>(value).unwrap(), entry);
    }
}
