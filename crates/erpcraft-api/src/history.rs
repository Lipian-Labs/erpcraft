// SPDX-License-Identifier: AGPL-3.0-only
//! A record's history: the rows of the audit log about one record, as three routes send them:
//! `GET /api/v1/<plural>/{name}/history` and `GET /api/v1/<plural>/by-id/{id}/history` for a
//! record by name or by id, and `GET /api/v1/<path>/history` for a single record type's one record
//! (`/api/v1/tenant-settings/history`); newest first, a page at a time ([`crate::ListQuery`]:
//! `cursor` and `limit`).

use serde::{Deserialize, Serialize};

use crate::changes::Operation;

/// The last segment of a record's history path, after the record's own path.
pub const HISTORY_SEGMENT: &str = "history";

/// One row of a record's history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// The row's id; rows are sent newest first, so ids fall down a page.
    pub id: i64,
    /// The record's name when the row was written; `null` when the row may not keep it (a
    /// name that is personal data, or a single record type's record, which has none).
    pub record_name: Option<String>,
    /// What happened to the record.
    pub operation: Operation,
    /// Who did it.
    pub actor: HistoryActor,
    /// The agent key the change came through, by id, when an AI agent made it over MCP: `actor` is
    /// then the user the key acts as. `null` when the change did not come through MCP, and when an
    /// older server sent no such key.
    #[serde(default)]
    pub agent_key_id: Option<i64>,
    /// When, ISO 8601 in UTC (`2026-01-15T09:30:00Z`): the start of the transaction that made
    /// the change.
    pub at: String,
    /// What changed, as the audit log stores it: `fields` (each `{"kind": "value", "field",
    /// "old", "new"}`, or a kind that names the field without its values: `personal`, never
    /// kept, or `omitted`, left out because the row would have been too large) and `rows`
    /// (child-table rows added, removed or changed, whose `fields` take the same kinds), and,
    /// only when present, `omitted_rows`: the table fields whose rows changed but whose row
    /// changes were left out for size. Show `omitted` as "not kept", never as an empty value.
    /// Sensitive fields are never in it. A link value the reader's user permissions refuse today
    /// is `null`, its field named in [`HistoryEntry::hidden`].
    pub changes: serde_json::Value,
    /// The fields of `changes` whose old or new value is `null` because the reader may not see
    /// it (`["company"]`), so "was empty" and "not shown" differ; empty when nothing is hidden,
    /// and when an older server sent no such key.
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// Who made a change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryActor {
    /// A user of the tenant, by id.
    User {
        /// The user's id.
        user_id: i64,
    },
    /// ERPCraft itself; `name` says which part of it.
    System {
        /// The part of ERPCraft, a lower snake case word.
        name: String,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_entry_is_an_object_with_a_tagged_actor() {
        let entry = HistoryEntry {
            id: 12,
            record_name: Some("Acme".to_owned()),
            operation: Operation::Change,
            actor: HistoryActor::User { user_id: 3 },
            agent_key_id: Some(5),
            at: "2026-12-11T10:00:00Z".to_owned(),
            changes: json!({"fields": [], "rows": []}),
            hidden: vec!["company".to_owned()],
        };
        let value = serde_json::to_value(&entry).unwrap();
        assert_eq!(
            value,
            json!({
                "id": 12,
                "record_name": "Acme",
                "operation": "change",
                "actor": {"kind": "user", "user_id": 3},
                "agent_key_id": 5,
                "at": "2026-12-11T10:00:00Z",
                "changes": {"fields": [], "rows": []},
                "hidden": ["company"]
            })
        );
        assert_eq!(serde_json::from_value::<HistoryEntry>(value).unwrap(), entry);
        let system = HistoryActor::System { name: "importer".to_owned() };
        assert_eq!(
            serde_json::to_value(system).unwrap(),
            json!({"kind": "system", "name": "importer"})
        );
    }

    #[test]
    fn an_older_servers_entry_reads_as_nothing_hidden_and_no_agent() {
        let older = json!({
            "id": 12,
            "record_name": null,
            "operation": "change",
            "actor": {"kind": "system", "name": "importer"},
            "at": "2026-12-11T10:00:00Z",
            "changes": {"fields": [], "rows": []}
        });
        let entry = serde_json::from_value::<HistoryEntry>(older).unwrap();
        assert!(entry.hidden.is_empty());
        assert_eq!(entry.agent_key_id, None);
        // Sent as `null`, not left out, when the change came through no agent key.
        let sent = serde_json::to_value(entry).unwrap();
        assert_eq!(sent.get("agent_key_id"), Some(&serde_json::Value::Null));
    }
}
