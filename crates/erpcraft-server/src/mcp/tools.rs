// SPDX-License-Identifier: AGPL-3.0-only
//! The nine tools: their names, what an agent reads about them, and the hints its host goes by
//! when it decides whether to ask its user first. The set is fixed, whatever record types a
//! tenant has: an agent finds those with `list_record_types`.

use rmcp::handler::server::tool::schema_for_input;
use rmcp::model::{Tool, ToolAnnotations};

use super::arguments::{
    ChangeRecord, CreateRecord, DeleteRecord, DescribeRecordType, ListRecords, NoArguments,
    ReadRecord, RecordHistory,
};

/// One of the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolKind {
    /// The record types the user has any right on.
    ListRecordTypes,
    /// One record type's fields and the user's rights on it.
    DescribeRecordType,
    /// One page of a record type's records.
    ListRecords,
    /// One record and its version.
    ReadRecord,
    /// A new record.
    CreateRecord,
    /// Some fields of a record.
    UpdateRecord,
    /// All fields of a record.
    ReplaceRecord,
    /// A record, deleted.
    DeleteRecord,
    /// Who changed a record, when, and what.
    RecordHistory,
}

impl ToolKind {
    /// Every tool, in the order they are listed.
    pub(super) const ALL: [Self; 9] = [
        Self::ListRecordTypes,
        Self::DescribeRecordType,
        Self::ListRecords,
        Self::ReadRecord,
        Self::CreateRecord,
        Self::UpdateRecord,
        Self::ReplaceRecord,
        Self::DeleteRecord,
        Self::RecordHistory,
    ];

    /// The tool named `name`, if there is one.
    pub(super) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    /// The name an agent calls it by.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::ListRecordTypes => "list_record_types",
            Self::DescribeRecordType => "describe_record_type",
            Self::ListRecords => "list_records",
            Self::ReadRecord => "read_record",
            Self::CreateRecord => "create_record",
            Self::UpdateRecord => "update_record",
            Self::ReplaceRecord => "replace_record",
            Self::DeleteRecord => "delete_record",
            Self::RecordHistory => "record_history",
        }
    }

    /// `true` for the tools that change something.
    pub(super) const fn is_write(self) -> bool {
        matches!(
            self,
            Self::CreateRecord | Self::UpdateRecord | Self::ReplaceRecord | Self::DeleteRecord
        )
    }

    /// The tool as `tools/list` gives it.
    ///
    /// # Errors
    /// Why its input schema could not be made, which only a mistake in `super::arguments` can
    /// cause (a test makes them all).
    pub(super) fn definition(self) -> Result<Tool, String> {
        let schema = match self {
            Self::ListRecordTypes => schema_for_input::<NoArguments>(),
            Self::DescribeRecordType => schema_for_input::<DescribeRecordType>(),
            Self::ListRecords => schema_for_input::<ListRecords>(),
            Self::ReadRecord => schema_for_input::<ReadRecord>(),
            Self::CreateRecord => schema_for_input::<CreateRecord>(),
            Self::UpdateRecord | Self::ReplaceRecord => schema_for_input::<ChangeRecord>(),
            Self::DeleteRecord => schema_for_input::<DeleteRecord>(),
            Self::RecordHistory => schema_for_input::<RecordHistory>(),
        }?;
        Ok(Tool::new(self.name(), self.description(), schema)
            .with_title(self.title())
            .with_annotations(self.annotations()))
    }

    /// The name a person reads in their agent's host.
    const fn title(self) -> &'static str {
        match self {
            Self::ListRecordTypes => "List record types",
            Self::DescribeRecordType => "Describe a record type",
            Self::ListRecords => "List records",
            Self::ReadRecord => "Read a record",
            Self::CreateRecord => "Create a record",
            Self::UpdateRecord => "Update a record",
            Self::ReplaceRecord => "Replace a record",
            Self::DeleteRecord => "Delete a record",
            Self::RecordHistory => "Read a record's history",
        }
    }

    /// What it does and when to use it, for the agent.
    const fn description(self) -> &'static str {
        match self {
            Self::ListRecordTypes => {
                "Lists the record types you may use, with your rights on each. Start here: the \
                 other tools take a record type's name from this list."
            }
            Self::DescribeRecordType => {
                "Describes one record type: its fields, their types, which are required or \
                 read-only, what its links point to, and your rights. Read it before you create \
                 or change a record of that type."
            }
            Self::ListRecords => {
                "Lists records of one record type, a page at a time, optionally only those whose \
                 fields meet filters (eq, ne or in; describe_record_type names the fields). When \
                 has_more is true, call it again with the cursor it returned and the same \
                 filters."
            }
            Self::ReadRecord => {
                "Reads one record, by name or by id. The result holds the record and its version; \
                 changing or deleting the record needs that version."
            }
            Self::CreateRecord => {
                "Creates one record and returns it with its version. Give an idempotency_key and \
                 send the same one if you retry, so the record is created once."
            }
            Self::UpdateRecord => {
                "Changes the fields you give of one record and leaves the others as they are. \
                 Needs the version read_record gave; returns the record with its new version. \
                 Give an idempotency_key and send the same one if you retry."
            }
            Self::ReplaceRecord => {
                "Replaces all the fields of one record: a field you leave out is cleared. Use \
                 update_record to change only some. Needs the version read_record gave; returns \
                 the record with its new version. Give an idempotency_key and send the same one \
                 if you retry."
            }
            Self::DeleteRecord => {
                "Deletes one record for good, with its attachments. Needs the version read_record \
                 gave. Refused while other records link to it. Give an idempotency_key and send \
                 the same one if you retry."
            }
            Self::RecordHistory => {
                "Lists the changes made to one record, newest first, a page at a time: who made \
                 each, when, and what changed. agent_key_id is the agent key a change was made \
                 with, or null if it was not made by an agent."
            }
        }
    }

    /// The hints for the agent's host. A create only adds, so it is not destructive. No write is
    /// marked idempotent: without an idempotency key a repeated create makes another record, and
    /// a repeated change with the old version is refused. The world is closed: one database.
    fn annotations(self) -> ToolAnnotations {
        let is_destructive = self.is_write() && self != Self::CreateRecord;
        ToolAnnotations::new()
            .read_only(!self.is_write())
            .destructive(is_destructive)
            .idempotent(!self.is_write())
            .open_world(false)
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::MAX_LIMIT;
    use serde_json::{Value, json};

    use super::*;

    fn schema(tool: ToolKind) -> Value {
        Value::Object(tool.definition().unwrap().input_schema.as_ref().clone())
    }

    fn required(tool: ToolKind) -> Vec<String> {
        let schema = schema(tool);
        let names = schema["required"].as_array().cloned().unwrap_or_default();
        let mut names: Vec<String> =
            names.iter().map(|name| name.as_str().unwrap().to_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn every_tool_is_found_by_its_name_and_has_an_object_schema() {
        for tool in ToolKind::ALL {
            assert_eq!(ToolKind::named(tool.name()), Some(tool));
            let schema = schema(tool);
            assert_eq!(schema["type"], json!("object"), "{tool:?}");
            assert_eq!(schema["additionalProperties"], json!(false), "{tool:?}");
        }
        assert_eq!(ToolKind::named("drop_database"), None);
    }

    #[test]
    fn every_argument_is_described() {
        for tool in ToolKind::ALL {
            let schema = schema(tool);
            for (name, argument) in schema["properties"].as_object().into_iter().flatten() {
                let description = argument["description"].as_str().unwrap_or_default();
                assert!(!description.is_empty(), "{tool:?} {name}");
            }
        }
    }

    #[test]
    fn a_change_and_a_delete_need_a_version_and_a_key_is_optional() {
        assert_eq!(required(ToolKind::UpdateRecord), ["fields", "record_type", "version"]);
        assert_eq!(required(ToolKind::ReplaceRecord), ["fields", "record_type", "version"]);
        assert_eq!(required(ToolKind::DeleteRecord), ["record_type", "version"]);
        assert_eq!(required(ToolKind::CreateRecord), ["fields", "record_type"]);
    }

    #[test]
    fn the_limit_is_the_apis_own() {
        for tool in [ToolKind::ListRecords, ToolKind::RecordHistory] {
            let schema = schema(tool);
            let limit = &schema["properties"]["limit"];
            assert_eq!(limit["minimum"], json!(1), "{tool:?}");
            assert_eq!(limit["maximum"], json!(MAX_LIMIT), "{tool:?}");
        }
    }

    #[test]
    fn the_hints_tell_reads_additions_and_destructive_changes_apart() {
        for tool in ToolKind::ALL {
            let hints = tool.definition().unwrap().annotations.unwrap();
            assert_eq!(hints.read_only_hint, Some(!tool.is_write()), "{tool:?}");
            assert_eq!(hints.idempotent_hint, Some(!tool.is_write()), "{tool:?}");
            assert_eq!(hints.open_world_hint, Some(false), "{tool:?}");
            let destroys = matches!(
                tool,
                ToolKind::UpdateRecord | ToolKind::ReplaceRecord | ToolKind::DeleteRecord
            );
            assert_eq!(hints.destructive_hint, Some(destroys), "{tool:?}");
        }
    }
}
