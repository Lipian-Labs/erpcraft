// SPDX-License-Identifier: AGPL-3.0-only
//! Where a tool's request goes: the path of a record type's collection, of one record, or of its
//! history, found in the route table and filled in. What an agent writes is only ever one path
//! segment or one query value: [`encode`] leaves nothing in it that could start another segment,
//! climb out of one, or spell a segment of the API's own (`by-id`, `history`).

use erpcraft_api::{HISTORY_SEGMENT, RECORD_TYPES_PATH};
use erpcraft_meta::{ItemKey, Operation};

use crate::records::{RouteTable, RouteTarget};
use crate::respond::{AgentRefusal, ServerError};

/// The placeholder of the name in a by-name path template.
const NAME_PLACEHOLDER: &str = "{name}";

/// The placeholder of the id in a by-id path template.
const ID_PLACEHOLDER: &str = "{id}";

/// The text of a call on an ordinary record type that names no record, or names it twice.
const ONE_KEY: &str = "Give the record's name or its id: one of the two, not both.";

/// The text of a call on a single record type that names a record.
const NO_KEY: &str = "This is a single record type: it has one record, so give neither a name \
     nor an id.";

/// The text of an empty name.
const EMPTY_NAME: &str = "The name is empty. Give the record's name or its id.";

/// The record a tool call names: its record type, and its name or its id, as the agent gave
/// them.
#[derive(Debug, Clone, Copy)]
pub(super) struct RecordRef<'a> {
    /// The record type's name.
    pub(super) record_type: &'a str,
    /// The record's name, if given.
    pub(super) name: Option<&'a str>,
    /// The record's id, if given.
    pub(super) id: Option<i64>,
}

/// The path of `record_type`'s description. An empty name would be the path of the list, so it
/// is answered here, as the name no record type has.
pub(super) fn description_path(record_type: &str) -> Result<String, ServerError> {
    if record_type.is_empty() {
        return Err(ServerError::NoSuchRecordType);
    }
    Ok(format!("{RECORD_TYPES_PATH}/{}", encode(record_type)))
}

/// The path that serves `operation` (a list or a create) on `record_type` as a whole.
///
/// # Errors
/// [`ServerError::NoSuchRecordType`], or [`AgentRefusal::NotServed`] when the record type has no
/// such route (a single record type; the create of users, which the user routes replace).
pub(super) fn collection_path(
    routes: &RouteTable,
    record_type: &str,
    operation: Operation,
) -> Result<String, ServerError> {
    known(routes, record_type)?;
    served(route(routes, record_type, None), operation).map(str::to_owned)
}

/// The path that serves `operation` on one record.
///
/// # Errors
/// As [`collection_path`], or [`ServerError::BadRequest`] when the record is not named in the
/// one way its record type takes.
pub(super) fn record_path(
    routes: &RouteTable,
    record: RecordRef<'_>,
    operation: Operation,
) -> Result<String, ServerError> {
    known(routes, record.record_type)?;
    let is_single = route(routes, record.record_type, Some(ItemKey::Single)).is_some();
    let template = |key| served(route(routes, record.record_type, Some(key)), operation);
    match (is_single, record.name, record.id) {
        (true, None, None) => template(ItemKey::Single).map(str::to_owned),
        (true, _, _) => Err(ServerError::BadRequest(NO_KEY)),
        (false, Some(""), None) => Err(ServerError::BadRequest(EMPTY_NAME)),
        (false, Some(name), None) => {
            Ok(template(ItemKey::Name)?.replace(NAME_PLACEHOLDER, &encode(name)))
        }
        (false, None, Some(id)) => {
            Ok(template(ItemKey::Id)?.replace(ID_PLACEHOLDER, &id.to_string()))
        }
        (false, _, _) => Err(ServerError::BadRequest(ONE_KEY)),
    }
}

/// The path that reads the record a stored answer holds: by its `id`, as its name may be another
/// record's by now, or without one for a single record type.
///
/// # Errors
/// As [`record_path`].
pub(super) fn stored_record_path(
    routes: &RouteTable,
    record_type: &str,
    id: Option<i64>,
) -> Result<String, ServerError> {
    let is_single = route(routes, record_type, Some(ItemKey::Single)).is_some();
    let id = id.filter(|_| !is_single);
    record_path(routes, RecordRef { record_type, name: None, id }, Operation::Read)
}

/// The path of one record's history.
///
/// # Errors
/// As [`record_path`].
pub(super) fn history_path(
    routes: &RouteTable,
    record: RecordRef<'_>,
) -> Result<String, ServerError> {
    Ok(format!("{}/{HISTORY_SEGMENT}", record_path(routes, record, Operation::Read)?))
}

/// Which page of a list or a history a call asks for.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Paging<'a> {
    /// The cursor of the page before, if any.
    pub(super) cursor: Option<&'a str>,
    /// How many entries at most, if given.
    pub(super) limit: Option<u32>,
}

/// `path` with the paging of a list and its filters (the JSON array, before encoding), when
/// any is asked for. The API checks every value.
pub(super) fn paged(path: String, paging: Paging<'_>, filters: Option<&str>) -> String {
    let cursor = paging.cursor.map(|cursor| format!("cursor={}", encode(cursor)));
    let limit = paging.limit.map(|limit| format!("limit={limit}"));
    let filters = filters.map(|filters| format!("filters={}", encode(filters)));
    let query: Vec<String> = cursor.into_iter().chain(limit).chain(filters).collect();
    if query.is_empty() { path } else { format!("{path}?{}", query.join("&")) }
}

/// `text` as one path segment or query value: every byte but ASCII letters and digits
/// percent-encoded, the unreserved `-`, `.`, `_` and `~` too, so `..` is no dot segment and a
/// record named `by-id` does not read as the API's own segment.
fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&hex::encode_upper([byte]));
        }
    }
    encoded
}

/// Refuses a record type no route names: unknown, or a child record type, which has none.
fn known(routes: &RouteTable, record_type: &str) -> Result<(), ServerError> {
    let is_known = routes.iter().any(|(_, target)| target.record_type == record_type);
    if is_known { Ok(()) } else { Err(ServerError::NoSuchRecordType) }
}

/// The path template of `record_type` that names records by `key`, and what it serves.
fn route<'a>(
    routes: &'a RouteTable,
    record_type: &str,
    key: Option<ItemKey>,
) -> Option<(&'a str, &'a RouteTarget)> {
    routes.iter().find(|(_, target)| target.record_type == record_type && target.item_key == key)
}

/// The path of `route`, if it serves `operation`.
fn served<'a>(
    route: Option<(&'a str, &'a RouteTarget)>,
    operation: Operation,
) -> Result<&'a str, ServerError> {
    route
        .filter(|(_, target)| target.status_of(operation).is_some())
        .map(|(path, _)| path)
        .ok_or(ServerError::Agent(AgentRefusal::NotServed))
}

#[cfg(test)]
mod tests {
    use axum::http::Uri;

    use super::*;

    fn table() -> RouteTable {
        RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    fn named<'a>(record_type: &'a str, name: &'a str) -> RecordRef<'a> {
        RecordRef { record_type, name: Some(name), id: None }
    }

    const SINGLE: RecordRef<'static> =
        RecordRef { record_type: "tenant_settings", name: None, id: None };

    #[test]
    fn a_stored_record_is_read_by_its_id_and_a_single_one_without() {
        let table = table();
        let company = stored_record_path(&table, "company", Some(7)).unwrap();
        assert_eq!(company, "/api/v1/companies/by-id/7");
        let single = stored_record_path(&table, "tenant_settings", Some(7)).unwrap();
        assert_eq!(single, "/api/v1/tenant-settings");
        assert!(stored_record_path(&table, "company", None).is_err());
    }

    #[test]
    fn a_name_is_always_one_segment_below_the_collection() {
        let table = table();
        for (name, encoded) in [
            ("Acme Ltd", "Acme%20Ltd"),
            ("a/b", "a%2Fb"),
            ("50%", "50%25"),
            ("%2F", "%252F"),
            ("why?", "why%3F"),
            ("#1", "%231"),
            ("..", "%2E%2E"),
            (".", "%2E"),
            ("by-id", "by%2Did"),
            ("../users", "%2E%2E%2Fusers"),
            ("Café", "Caf%C3%A9"),
            ("{id}", "%7Bid%7D"),
        ] {
            let path = record_path(&table, named("company", name), Operation::Read).unwrap();
            assert_eq!(path, format!("/api/v1/companies/{encoded}"), "{name:?}");
            let uri: Uri = path.parse().unwrap();
            assert_eq!((uri.path(), uri.query()), (path.as_str(), None), "{name:?}");
        }
    }

    #[test]
    fn a_record_is_reached_by_name_by_id_or_as_the_single_one() {
        let table = table();
        let by_id = RecordRef { record_type: "company", name: None, id: Some(7) };
        assert_eq!(
            record_path(&table, by_id, Operation::Delete).unwrap(),
            "/api/v1/companies/by-id/7"
        );
        assert_eq!(
            record_path(&table, SINGLE, Operation::Replace).unwrap(),
            "/api/v1/tenant-settings"
        );
        assert_eq!(
            history_path(&table, named("company", "by-id")).unwrap(),
            "/api/v1/companies/by%2Did/history"
        );
        assert_eq!(history_path(&table, SINGLE).unwrap(), "/api/v1/tenant-settings/history");
    }

    #[test]
    fn a_record_named_in_the_wrong_way_is_a_bad_request() {
        let table = table();
        let both = RecordRef { record_type: "company", name: Some("A"), id: Some(1) };
        let neither = RecordRef { record_type: "company", name: None, id: None };
        let single = RecordRef { id: Some(1), ..SINGLE };
        for (record, message) in [
            (both, ONE_KEY),
            (neither, ONE_KEY),
            (named("company", ""), EMPTY_NAME),
            (single, NO_KEY),
        ] {
            let error = record_path(&table, record, Operation::Read).unwrap_err();
            let ServerError::BadRequest(text) = error else { panic!("{record:?}: {error:?}") };
            assert_eq!(text, message, "{record:?}");
        }
    }

    #[test]
    fn unknown_and_child_record_types_are_no_record_type() {
        let table = table();
        for unknown in ["", "no_such_type", "companies", "Company", "user__roles", "../company"] {
            let listed = collection_path(&table, unknown, Operation::List);
            assert!(matches!(listed, Err(ServerError::NoSuchRecordType)), "{unknown:?}");
            let read = record_path(&table, named(unknown, "A"), Operation::Read);
            assert!(matches!(read, Err(ServerError::NoSuchRecordType)), "{unknown:?}");
        }
        assert!(matches!(description_path(""), Err(ServerError::NoSuchRecordType)));
    }

    #[test]
    fn what_a_record_type_does_not_serve_is_said_and_users_are_never_created() {
        let table = table();
        let refused = [
            collection_path(&table, "user", Operation::Create),
            collection_path(&table, "tenant_settings", Operation::List),
            record_path(&table, SINGLE, Operation::Delete),
            record_path(&table, SINGLE, Operation::Update),
        ];
        for path in refused {
            let is_refused = matches!(path, Err(ServerError::Agent(AgentRefusal::NotServed)));
            assert!(is_refused, "{path:?}");
        }
        assert!(collection_path(&table, "user", Operation::List).is_ok());
    }

    #[test]
    fn paging_is_added_only_when_asked_for_and_stays_in_the_query() {
        let paged = |cursor, limit| paged("/p".to_owned(), Paging { cursor, limit }, None);
        assert_eq!(paged(None, None), "/p");
        assert_eq!(paged(None, Some(5)), "/p?limit=5");
        assert_eq!(paged(Some("a&limit=9#"), Some(5)), "/p?cursor=a%26limit%3D9%23&limit=5");
        let filtered = super::paged("/p".to_owned(), Paging::default(), Some("[]&x"));
        assert_eq!(filtered, "/p?filters=%5B%5D%26x");
    }
}
