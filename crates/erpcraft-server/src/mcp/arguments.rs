// SPDX-License-Identifier: AGPL-3.0-only
//! What each tool takes. The input schemas an agent reads are derived from these structs, the
//! field comments becoming the argument descriptions, so they are written for the agent. A
//! field no tool has is refused, so a misspelt `version` is never dropped. No argument is a
//! credential.

use erpcraft_api::{FieldFilter, FilterOp};
use rmcp::model::JsonObject;
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

/// A tool that takes nothing.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct NoArguments {}

/// `describe_record_type`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DescribeRecordType {
    /// The record type's name, as list_record_types gives it, for example "company".
    pub(super) name: String,
}

/// `list_records`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListRecords {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The cursor of the previous page's result, to get the next page. Leave it out for the
    /// first page.
    pub(super) cursor: Option<String>,
    /// How many records to return, from 1 to 100. 20 if left out.
    #[schemars(range(min = 1, max = 100))]
    pub(super) limit: Option<u32>,
    /// Conditions on the records' fields, all of which a record must meet to be listed; leave
    /// it out to list every record you may read. At most 16. Send the same filters again with
    /// the cursor for the next page.
    pub(super) filters: Option<Vec<ListFilter>>,
}

/// One condition of `list_records`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ListFilter {
    /// The field's name, as describe_record_type gives it. Table fields and secrets can't be
    /// filtered on.
    pub(super) field: String,
    /// How the field is compared with value.
    pub(super) op: ListFilterOp,
    /// What the field is compared with, as read_record shows the field: text for a data, select
    /// or link field (a link by the linked record's name), a whole number for an int, a
    /// decimal string of minor units for money ("1050"), "YYYY-MM-DD" for a date, true or false
    /// for a check, or null for no value. For "in", an array of 1 to 100 of them.
    pub(super) value: serde_json::Value,
}

/// How a `list_records` condition compares.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ListFilterOp {
    /// The field holds the value.
    Eq,
    /// The field does not hold the value.
    Ne,
    /// The field holds one of the values.
    In,
}

impl From<ListFilter> for FieldFilter {
    fn from(filter: ListFilter) -> Self {
        let op = match filter.op {
            ListFilterOp::Eq => FilterOp::Eq,
            ListFilterOp::Ne => FilterOp::Ne,
            ListFilterOp::In => FilterOp::In,
        };
        Self { field: filter.field, op, value: filter.value }
    }
}

/// `read_record`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadRecord {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The record's name. Give the name or the id, not both; neither for a single record type.
    pub(super) name: Option<String>,
    /// The record's numeric id. Give the name or the id, not both; neither for a single record
    /// type.
    pub(super) id: Option<i64>,
}

/// `create_record`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateRecord {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The new record's fields, by field name, as describe_record_type gives them. A link field
    /// takes the name of the record it links to; "_links" may give ids instead, as a read
    /// returns them.
    pub(super) fields: JsonObject,
    /// A key for this one change: 1 to 128 visible ASCII characters without spaces. Give a new
    /// one for each change and send the same one again when you retry it, so the change is made
    /// once. Left out, every call is a new change.
    pub(super) idempotency_key: Option<String>,
}

/// `update_record` and `replace_record`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeRecord {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The record's name. Give the name or the id, not both; neither for a single record type.
    pub(super) name: Option<String>,
    /// The record's numeric id. Give the name or the id, not both; neither for a single record
    /// type.
    pub(super) id: Option<i64>,
    /// The version read_record gave with the record. The change is refused if the record has
    /// changed since; read it again then.
    pub(super) version: String,
    /// The record's fields, by field name, as describe_record_type gives them. A link field
    /// takes the name of the record it links to; "_links" may give ids instead, as a read
    /// returns them.
    pub(super) fields: JsonObject,
    /// A key for this one change: 1 to 128 visible ASCII characters without spaces. Give a new
    /// one for each change and send the same one again when you retry it, so the change is made
    /// once. Left out, every call is a new change.
    pub(super) idempotency_key: Option<String>,
}

/// `delete_record`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DeleteRecord {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The record's name. Give the name or the id, not both.
    pub(super) name: Option<String>,
    /// The record's numeric id. Give the name or the id, not both.
    pub(super) id: Option<i64>,
    /// The version read_record gave with the record. The delete is refused if the record has
    /// changed since; read it again then.
    pub(super) version: String,
    /// A key for this one change: 1 to 128 visible ASCII characters without spaces. Give a new
    /// one for each change and send the same one again when you retry it, so the change is made
    /// once. Left out, every call is a new change.
    pub(super) idempotency_key: Option<String>,
}

/// `record_history`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordHistory {
    /// The record type's name, as list_record_types gives it.
    pub(super) record_type: String,
    /// The record's name. Give the name or the id, not both; neither for a single record type.
    pub(super) name: Option<String>,
    /// The record's numeric id. Give the name or the id, not both; neither for a single record
    /// type.
    pub(super) id: Option<i64>,
    /// The cursor of the previous page's result, to get the next page. Leave it out for the
    /// first page.
    pub(super) cursor: Option<String>,
    /// How many changes to return, from 1 to 100. 20 if left out.
    #[schemars(range(min = 1, max = 100))]
    pub(super) limit: Option<u32>,
}
