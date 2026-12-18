// SPDX-License-Identifier: AGPL-3.0-only
//! From a tool call to the one API request it makes: [`ToolCall`] is the call with its arguments
//! read, [`ToolCall::request`] the request, built as any API client would build it. Nothing here
//! decides what is allowed: the routes do.

use axum::body::Body;
use axum::http::{HeaderValue, Method, Request, header};
use erpcraft_api::{
    FieldFilter, IDEMPOTENCY_KEY_HEADER, IF_MATCH_HEADER, ListQuery, RECORD_TYPES_PATH,
    RecordVersion,
};
use erpcraft_meta::Operation;
use rmcp::model::JsonObject;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::arguments::{
    ChangeRecord, CreateRecord, DeleteRecord, DescribeRecordType, ListFilter, ListRecords,
    NoArguments, ReadRecord, RecordHistory,
};
use super::target::{
    Paging, RecordRef, collection_path, description_path, history_path, paged, record_path,
};
use super::tools::ToolKind;
use crate::edge::{RequestId, is_visible_key};
use crate::records::RouteTable;
use crate::respond::ServerError;

/// The text of a version that `read_record` can't have given.
const BAD_VERSION: &str =
    "The version is not one a record has. Read the record and use the version it comes with.";

/// The text of an idempotency key the API would not take.
const BAD_KEY: &str =
    "The idempotency_key must be 1 to 128 visible ASCII characters without spaces.";

/// The text of a call whose values are too long to be a request.
const TOO_LONG: &str = "The request could not be made from these arguments: one is too long.";

/// The text of filters that can't be written as the API's JSON, which JSON values always can.
const UNWRITABLE_FILTERS: &str = "The filters could not be written as JSON.";

/// The media type of every body.
const JSON: HeaderValue = HeaderValue::from_static("application/json");

/// A tool call with its arguments read.
#[derive(Debug)]
pub(super) enum ToolCall {
    /// `list_record_types`.
    ListTypes,
    /// `describe_record_type`.
    Describe(DescribeRecordType),
    /// `list_records`.
    List(ListRecords),
    /// `read_record`.
    Read(ReadRecord),
    /// `create_record`.
    Create(CreateRecord),
    /// `update_record`.
    Update(ChangeRecord),
    /// `replace_record`.
    Replace(ChangeRecord),
    /// `delete_record`.
    Delete(DeleteRecord),
    /// `record_history`.
    History(RecordHistory),
}

impl ToolCall {
    /// `tool` called with `arguments`.
    ///
    /// # Errors
    /// What is wrong with the arguments: one missing, misspelt or of the wrong type.
    pub(super) fn read(tool: ToolKind, arguments: JsonObject) -> Result<Self, serde_json::Error> {
        Ok(match tool {
            ToolKind::ListRecordTypes => {
                let NoArguments {} = read(arguments)?;
                Self::ListTypes
            }
            ToolKind::DescribeRecordType => Self::Describe(read(arguments)?),
            ToolKind::ListRecords => Self::List(read(arguments)?),
            ToolKind::ReadRecord => Self::Read(read(arguments)?),
            ToolKind::CreateRecord => Self::Create(read(arguments)?),
            ToolKind::UpdateRecord => Self::Update(read(arguments)?),
            ToolKind::ReplaceRecord => Self::Replace(read(arguments)?),
            ToolKind::DeleteRecord => Self::Delete(read(arguments)?),
            ToolKind::RecordHistory => Self::History(read(arguments)?),
        })
    }

    /// The record type whose records the call is about; `None` for the two tools that answer
    /// about record types themselves.
    pub(super) fn record_type(&self) -> Option<&str> {
        match self {
            Self::ListTypes | Self::Describe(_) => None,
            Self::List(call) => Some(&call.record_type),
            Self::Read(call) => Some(&call.record_type),
            Self::Create(call) => Some(&call.record_type),
            Self::Update(call) | Self::Replace(call) => Some(&call.record_type),
            Self::Delete(call) => Some(&call.record_type),
            Self::History(call) => Some(&call.record_type),
        }
    }

    /// The API request the call makes.
    ///
    /// # Errors
    /// [`ServerError`] for a record type no route names, an operation it does not offer, or a
    /// value no request can carry.
    pub(super) fn request(self, routes: &RouteTable) -> Result<Request<Body>, ServerError> {
        match self {
            Self::ListTypes => get(RECORD_TYPES_PATH),
            Self::Describe(call) => get(&description_path(&call.name)?),
            Self::List(call) => list(call, routes),
            Self::Read(call) => {
                let record = reference(&call.record_type, (call.name.as_deref(), call.id));
                get(&record_path(routes, record, Operation::Read)?)
            }
            Self::Create(call) => {
                let path = collection_path(routes, &call.record_type, Operation::Create)?;
                let guard = Guard { version: None, key: call.idempotency_key };
                write((Method::POST, &path), guard, Some(call.fields))
            }
            Self::Update(call) => change((Method::PATCH, Operation::Update), call, routes),
            Self::Replace(call) => change((Method::PUT, Operation::Replace), call, routes),
            Self::Delete(call) => {
                let record = reference(&call.record_type, (call.name.as_deref(), call.id));
                let path = record_path(routes, record, Operation::Delete)?;
                let guard = Guard { version: Some(call.version), key: call.idempotency_key };
                write((Method::DELETE, &path), guard, None)
            }
            Self::History(call) => {
                let record = reference(&call.record_type, (call.name.as_deref(), call.id));
                let path = history_path(routes, record)?;
                let paging = Paging { cursor: call.cursor.as_deref(), limit: call.limit };
                get(&paged(path, paging, None))
            }
        }
    }
}

/// What makes a write safe: the version it expects and the key it is retried under.
struct Guard {
    /// The record's version as it was read; `None` for a create.
    version: Option<String>,
    /// The agent's idempotency key, if it gave one.
    key: Option<String>,
}

/// A request that reads `uri`.
pub(super) fn get(uri: &str) -> Result<Request<Body>, ServerError> {
    Request::get(uri).body(Body::empty()).map_err(unusable)
}

/// A list's request: its paging and its filters in the query.
fn list(call: ListRecords, routes: &RouteTable) -> Result<Request<Body>, ServerError> {
    let path = collection_path(routes, &call.record_type, Operation::List)?;
    let filters = filters_param(call.filters)?;
    let paging = Paging { cursor: call.cursor.as_deref(), limit: call.limit };
    get(&paged(path, paging, filters.as_deref()))
}

/// The `filters` query value of a list: the agent's filters as the API's JSON array, or `None`
/// when it gave none. The API checks them.
fn filters_param(filters: Option<Vec<ListFilter>>) -> Result<Option<String>, ServerError> {
    let query = ListQuery::filtered(
        filters.unwrap_or_default().into_iter().map(FieldFilter::from).collect(),
    );
    query.filters_param().map_err(|source| ServerError::malformed(UNWRITABLE_FILTERS, source))
}

fn read<T: DeserializeOwned>(arguments: JsonObject) -> Result<T, serde_json::Error> {
    serde_json::from_value(Value::Object(arguments))
}

fn reference<'a>(
    record_type: &'a str,
    (name, id): (Option<&'a str>, Option<i64>),
) -> RecordRef<'a> {
    RecordRef { record_type, name, id }
}

/// An update or a replace of one record.
fn change(
    (method, operation): (Method, Operation),
    call: ChangeRecord,
    routes: &RouteTable,
) -> Result<Request<Body>, ServerError> {
    let record = reference(&call.record_type, (call.name.as_deref(), call.id));
    let path = record_path(routes, record, operation)?;
    let guard = Guard { version: Some(call.version), key: call.idempotency_key };
    write((method, &path), guard, Some(call.fields))
}

/// A write to `uri` with `fields` as its body, the version as `If-Match` and the idempotency
/// key, a fresh random one if the agent gave none.
fn write(
    (method, uri): (Method, &str),
    guard: Guard,
    fields: Option<JsonObject>,
) -> Result<Request<Body>, ServerError> {
    let key = match guard.key {
        Some(key) if is_visible_key(&key) => key,
        Some(_) => return Err(ServerError::BadRequest(BAD_KEY)),
        None => RequestId::fresh().as_str().to_owned(),
    };
    let mut builder =
        Request::builder().method(method).uri(uri).header(IDEMPOTENCY_KEY_HEADER, key);
    if let Some(version) = guard.version {
        let version = RecordVersion::new(&version).ok_or(ServerError::BadRequest(BAD_VERSION))?;
        builder = builder.header(IF_MATCH_HEADER, version.to_entity_tag());
    }
    let body = match fields {
        Some(fields) => {
            builder = builder.header(header::CONTENT_TYPE, JSON);
            Body::from(Value::Object(fields).to_string())
        }
        None => Body::empty(),
    };
    builder.body(body).map_err(unusable)
}

/// The refusal of arguments no request can be built from. Paths are percent-encoded, versions
/// and keys checked, so only a value too long for a URI is left.
fn unusable(error: axum::http::Error) -> ServerError {
    ServerError::malformed(TOO_LONG, error)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(tool: ToolKind, arguments: Value) -> Result<ToolCall, serde_json::Error> {
        ToolCall::read(tool, arguments.as_object().unwrap().clone())
    }

    fn request(tool: ToolKind, arguments: Value) -> Result<Request<Body>, ServerError> {
        let routes = RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap();
        call(tool, arguments).unwrap().request(&routes)
    }

    fn header<'a>(request: &'a Request<Body>, name: &str) -> Option<&'a str> {
        request.headers().get(name).map(|value| value.to_str().unwrap())
    }

    fn refusal(tool: ToolKind, arguments: Value) -> &'static str {
        match request(tool, arguments).unwrap_err() {
            ServerError::BadRequest(message) | ServerError::Malformed { message, .. } => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn each_tool_makes_its_request() {
        let named = json!({ "record_type": "company", "name": "A" });
        let change = json!({ "record_type": "company", "id": 7, "version": "1", "fields": {} });
        let delete = json!({ "record_type": "company", "id": 7, "version": "1" });
        for (tool, arguments, expected) in [
            (ToolKind::ListRecordTypes, json!({}), "GET /api/v1/meta/record-types"),
            (
                ToolKind::DescribeRecordType,
                json!({ "name": "tenant_settings" }),
                "GET /api/v1/meta/record-types/tenant%5Fsettings",
            ),
            (
                ToolKind::ListRecords,
                json!({ "record_type": "company", "limit": 3 }),
                "GET /api/v1/companies?limit=3",
            ),
            (ToolKind::ReadRecord, named.clone(), "GET /api/v1/companies/A"),
            (
                ToolKind::CreateRecord,
                json!({ "record_type": "company", "fields": {} }),
                "POST /api/v1/companies",
            ),
            (ToolKind::UpdateRecord, change.clone(), "PATCH /api/v1/companies/by-id/7"),
            (ToolKind::ReplaceRecord, change, "PUT /api/v1/companies/by-id/7"),
            (ToolKind::DeleteRecord, delete, "DELETE /api/v1/companies/by-id/7"),
            (ToolKind::RecordHistory, named, "GET /api/v1/companies/A/history"),
        ] {
            let request = request(tool, arguments).unwrap();
            assert_eq!(format!("{} {}", request.method(), request.uri()), expected, "{tool:?}");
            assert_eq!(header(&request, IDEMPOTENCY_KEY_HEADER).is_some(), tool.is_write());
        }
    }

    #[test]
    fn a_list_carries_its_filters_as_one_encoded_json_array() {
        let arguments = json!({
            "record_type": "company", "cursor": "i4",
            "filters": [{ "field": "tax_id", "op": "in", "value": ["A", null] }],
        });
        let request = request(ToolKind::ListRecords, arguments).unwrap();
        let array = "%5B%7B%22field%22%3A%22tax%5Fid%22%2C%22op%22%3A%22in%22%2C%22value%22%3A\
                     %5B%22A%22%2Cnull%5D%7D%5D";
        let expected = format!("/api/v1/companies?cursor=i4&filters={array}");
        assert_eq!(request.uri().to_string(), expected);
        let unknown_op = json!({
            "record_type": "company", "filters": [{ "field": "abbr", "op": "like", "value": "A" }],
        });
        assert!(call(ToolKind::ListRecords, unknown_op).is_err());
    }

    #[test]
    fn a_change_carries_its_version_and_its_key() {
        let arguments = json!({
            "record_type": "company", "name": "A", "version": "17", "fields": { "abbr": "B" },
            "idempotency_key": "change-1",
        });
        let request = request(ToolKind::UpdateRecord, arguments).unwrap();
        assert_eq!(header(&request, IF_MATCH_HEADER), Some("\"17\""));
        assert_eq!(header(&request, IDEMPOTENCY_KEY_HEADER), Some("change-1"));
        assert_eq!(header(&request, "content-type"), Some("application/json"));
    }

    #[test]
    fn a_write_without_a_key_gets_a_fresh_one_each_time() {
        let create = || {
            let arguments = json!({ "record_type": "company", "fields": {} });
            let request = request(ToolKind::CreateRecord, arguments).unwrap();
            assert_eq!(header(&request, IF_MATCH_HEADER), None);
            header(&request, IDEMPOTENCY_KEY_HEADER).unwrap().to_owned()
        };
        assert_ne!(create(), create());
    }

    #[test]
    fn a_version_or_a_key_no_header_can_carry_is_refused() {
        for version in ["", "*", "\"17\"", "1\r\nx-tenant: other", "é"] {
            let arguments = json!({ "record_type": "company", "id": 1, "version": version });
            assert_eq!(refusal(ToolKind::DeleteRecord, arguments), BAD_VERSION, "{version:?}");
        }
        for key in ["", "two words", "a\r\nb"] {
            let arguments =
                json!({ "record_type": "company", "fields": {}, "idempotency_key": key });
            assert_eq!(refusal(ToolKind::CreateRecord, arguments), BAD_KEY, "{key:?}");
        }
    }

    #[test]
    fn a_name_too_long_for_a_path_is_refused() {
        let arguments = json!({ "record_type": "company", "name": "n".repeat(70_000) });
        assert_eq!(refusal(ToolKind::ReadRecord, arguments), TOO_LONG);
    }

    #[test]
    fn missing_misspelt_and_mistyped_arguments_are_malformed() {
        for (tool, arguments) in [
            (ToolKind::ListRecordTypes, json!({ "all": true })),
            (ToolKind::DescribeRecordType, json!({})),
            (ToolKind::ReadRecord, json!({ "record_type": "company", "id": "7" })),
            (ToolKind::DeleteRecord, json!({ "record_type": "company", "id": 7 })),
            (
                ToolKind::UpdateRecord,
                json!({ "record_type": "company", "id": 7, "verson": "1", "fields": {} }),
            ),
            (ToolKind::CreateRecord, json!({ "record_type": "company", "fields": [] })),
        ] {
            assert!(call(tool, arguments.clone()).is_err(), "{tool:?} {arguments}");
        }
    }
}
