// SPDX-License-Identifier: AGPL-3.0-only
//! A description of the REST routes for each standalone and single record type.
//!
//! This is data for `erpcraft-server` (Axum, `docs/plan.md`) to mount later, not a running server.
//! Paths use Axum's `{param}` syntax. Child rows have no routes of their own: they travel inside
//! their parent's body, under the table field's name. A single record type (one record per
//! tenant) has one path, `/api/v1/<name>`, read with `GET` and replaced with `PUT`: no collection,
//! no name or id, no create or delete, since the tenant's record always exists.
//!
//! Records are keyed by a numeric id in the database (see [`crate::create_tables`]), and one record
//! can be addressed two ways:
//!
//! - by its name, `/api/v1/companies/{name}`, as people address it: the server resolves the name to
//!   the id within the caller's tenant at the edge, before any query;
//! - by its id, `/api/v1/companies/by-id/{id}`, as code that already holds the id does.
//!
//! The id path sits under a fixed `by-id` segment because a name may be all digits (an account
//! number, a numbering series), so `{id}` and `{name}` cannot share a segment. It is one segment
//! longer than the name path, so no name, not even `by-id`, can reach it. Link fields in request
//! and response bodies carry the target's name, resolved to and from the id at the edge;
//! [`RouteSet::links`] lists them with their targets so the server knows which fields to resolve.

use serde::Serialize;

use crate::definition::{FieldKind, RecordType};
use crate::error::MetaError;
use crate::ident::SqlIdent;
use crate::schema::Schema;

/// Prefix of every public API path (URL versioning).
pub const API_PREFIX: &str = "/api/v1";

/// The path parameter that addresses one record by name, resolved to the id by the server.
const NAME_PARAM: &str = "name";

/// The fixed segment in front of an id, so an all-digit name never reads as an id.
const ID_SEGMENT: &str = "by-id";

/// The path parameter that addresses one record by its numeric id.
const ID_PARAM: &str = "id";

/// HTTP method of a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    /// Read.
    Get,
    /// Create.
    Post,
    /// Replace.
    Put,
    /// Change some fields.
    Patch,
    /// Remove.
    Delete,
}

/// What a route does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// List records, paginated.
    List,
    /// Create a record.
    Create,
    /// Read one record.
    Read,
    /// Replace one record.
    Replace,
    /// Change some fields of one record.
    Update,
    /// Delete one record.
    Delete,
}

impl Operation {
    /// The HTTP method for the operation.
    pub fn method(self) -> HttpMethod {
        match self {
            Self::List | Self::Read => HttpMethod::Get,
            Self::Create => HttpMethod::Post,
            Self::Replace => HttpMethod::Put,
            Self::Update => HttpMethod::Patch,
            Self::Delete => HttpMethod::Delete,
        }
    }

    /// The status code of a successful reply.
    pub fn success_status(self) -> u16 {
        const OK: u16 = 200;
        const CREATED: u16 = 201;
        const NO_CONTENT: u16 = 204;
        match self {
            Self::List | Self::Read | Self::Replace | Self::Update => OK,
            Self::Create => CREATED,
            Self::Delete => NO_CONTENT,
        }
    }
}

/// How a route addresses one record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKey {
    /// By name (`{name}`), resolved to the id within the tenant by the server.
    Name,
    /// By numeric id (`by-id/{id}`).
    Id,
    /// The caller's tenant's one record of a single record type: nothing in the path.
    Single,
}

/// One route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Route {
    /// HTTP method.
    pub method: HttpMethod,
    /// Path template, e.g. `/api/v1/companies/{name}` or `/api/v1/companies/by-id/{id}`.
    pub path: String,
    /// What it does.
    pub operation: Operation,
    /// How the route addresses one record; `None` for the collection routes.
    pub item_key: Option<ItemKey>,
    /// Status code on success.
    pub success_status: u16,
}

/// A link field, whose value travels as the target's name and is stored as its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkField {
    /// The field.
    pub field: String,
    /// The record type it links to.
    pub target: String,
}

/// The routes of one record type and the fields its request bodies may carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteSet {
    /// The record type.
    pub record_type: String,
    /// Path of the collection; `None` for a single record type, which has none.
    pub collection_path: Option<String>,
    /// Path of one record: addressed by its name (`{name}`), which the server resolves to the id;
    /// for a single record type, the tenant's one record (`/api/v1/<name>`).
    pub item_path: String,
    /// Path of one record, addressed by its numeric id (`by-id/{id}`); `None` for a single record
    /// type, which has no id.
    pub id_item_path: Option<String>,
    /// The routes: the collection, then by name, then by id; for a single, read then replace.
    pub routes: Vec<Route>,
    /// Fields a create, replace or update body may set (read-only fields left out).
    pub writable_fields: Vec<String>,
    /// Table fields, whose rows travel inside the parent's body.
    pub child_tables: Vec<String>,
    /// Link fields of the record type, resolved between name and id at the edge. Links inside
    /// child rows are listed in the child record type's own fields, which travel in this body.
    pub links: Vec<LinkField>,
}

const ITEM_OPERATIONS: [Operation; 4] =
    [Operation::Read, Operation::Replace, Operation::Update, Operation::Delete];

/// What can be done to a single record type's one record: read it and replace it.
const SINGLE_OPERATIONS: [Operation; 2] = [Operation::Read, Operation::Replace];

/// The routes of every standalone and single record type, in schema order.
///
/// # Errors
/// [`MetaError`] if a name fails the identifier check again; this cannot happen for a schema built
/// by [`Schema::new`].
pub fn routes(schema: &Schema) -> Result<Vec<RouteSet>, MetaError> {
    schema
        .record_types()
        .iter()
        .filter(|record_type| !record_type.is_child())
        .map(route_set)
        .collect()
}

fn route_set(record_type: &RecordType) -> Result<RouteSet, MetaError> {
    if record_type.is_single() {
        return single_route_set(record_type);
    }
    let plural = SqlIdent::new("plural", &record_type.plural_name())?;
    let collection_path = format!("{API_PREFIX}/{}", plural.as_str().replace('_', "-"));
    let item_path = format!("{collection_path}/{{{NAME_PARAM}}}");
    let id_item_path = format!("{collection_path}/{ID_SEGMENT}/{{{ID_PARAM}}}");
    let mut routes = vec![
        route(Operation::List, &collection_path, None),
        route(Operation::Create, &collection_path, None),
    ];
    for (path, key) in [(&item_path, ItemKey::Name), (&id_item_path, ItemKey::Id)] {
        routes.extend(ITEM_OPERATIONS.map(|operation| route(operation, path, Some(key))));
    }
    let body = BodyFields::of(record_type);
    Ok(RouteSet {
        record_type: record_type.name.clone(),
        collection_path: Some(collection_path),
        item_path,
        id_item_path: Some(id_item_path),
        routes,
        writable_fields: body.writable_fields,
        child_tables: body.child_tables,
        links: body.links,
    })
}

/// A single record type's routes: one path, its name, read and replaced.
fn single_route_set(record_type: &RecordType) -> Result<RouteSet, MetaError> {
    let name = SqlIdent::new("record type", &record_type.path_name())?;
    let item_path = format!("{API_PREFIX}/{}", name.as_str().replace('_', "-"));
    let routes = SINGLE_OPERATIONS
        .iter()
        .map(|operation| route(*operation, &item_path, Some(ItemKey::Single)))
        .collect();
    let body = BodyFields::of(record_type);
    Ok(RouteSet {
        record_type: record_type.name.clone(),
        collection_path: None,
        item_path,
        id_item_path: None,
        routes,
        writable_fields: body.writable_fields,
        child_tables: body.child_tables,
        links: body.links,
    })
}

/// One route of `operation` on `path`.
fn route(operation: Operation, path: &str, item_key: Option<ItemKey>) -> Route {
    Route {
        method: operation.method(),
        path: path.to_owned(),
        operation,
        item_key,
        success_status: operation.success_status(),
    }
}

/// The fields a record type's request and response bodies carry.
struct BodyFields {
    writable_fields: Vec<String>,
    child_tables: Vec<String>,
    links: Vec<LinkField>,
}

impl BodyFields {
    fn of(record_type: &RecordType) -> Self {
        let writable_fields = record_type
            .fields()
            .filter(|field| !field.read_only)
            .map(|field| field.name.clone())
            .collect();
        let child_tables = record_type
            .fields()
            .filter(|field| matches!(field.kind, FieldKind::Table { .. }))
            .map(|field| field.name.clone())
            .collect();
        let links = record_type
            .fields()
            .filter_map(|field| match &field.kind {
                FieldKind::Link { target } => {
                    Some(LinkField { field: field.name.clone(), target: target.clone() })
                }
                _ => None,
            })
            .collect();
        Self { writable_fields, child_tables, links }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Field, NamingRule};

    #[test]
    fn paths_are_plural_lowercase_and_hyphenated() {
        let record_type =
            RecordType::standalone("mode_of_payment", "Mode of Payment", NamingRule::Custom)
                .plural("modes_of_payment")
                .section(
                    None,
                    vec![Field::int("n", "N"), Field::int("total", "Total").read_only()],
                );
        let schema = Schema::new(vec![record_type]).unwrap();
        let sets = routes(&schema).unwrap();
        let set = sets.first().unwrap();
        assert_eq!(set.collection_path.as_deref(), Some("/api/v1/modes-of-payment"));
        assert_eq!(set.item_path, "/api/v1/modes-of-payment/{name}");
        assert_eq!(set.writable_fields, ["n"]);
        let methods: Vec<(HttpMethod, u16)> = set
            .routes
            .iter()
            .filter(|route| route.item_key != Some(ItemKey::Id))
            .map(|route| (route.method, route.success_status))
            .collect();
        assert_eq!(
            methods,
            [
                (HttpMethod::Get, 200),
                (HttpMethod::Post, 201),
                (HttpMethod::Get, 200),
                (HttpMethod::Put, 200),
                (HttpMethod::Patch, 200),
                (HttpMethod::Delete, 204),
            ]
        );
    }

    fn company_routes() -> RouteSet {
        let currency = RecordType::standalone("currency", "Currency", NamingRule::Custom)
            .plural("currencies")
            .section(None, vec![Field::int("minor_units", "Minor units")]);
        let company = RecordType::standalone("company", "Company", NamingRule::Custom)
            .plural("companies")
            .section(None, vec![Field::link("default_currency", "Default currency", "currency")]);
        let schema = Schema::new(vec![currency, company]).unwrap();
        routes(&schema).unwrap().into_iter().find(|set| set.record_type == "company").unwrap()
    }

    #[test]
    fn every_item_operation_is_also_addressed_by_id() {
        let set = company_routes();
        assert_eq!(set.id_item_path.as_deref(), Some("/api/v1/companies/by-id/{id}"));
        let by_id: Vec<(Operation, HttpMethod, &str)> = set
            .routes
            .iter()
            .filter(|route| route.item_key == Some(ItemKey::Id))
            .map(|route| (route.operation, route.method, route.path.as_str()))
            .collect();
        let path = "/api/v1/companies/by-id/{id}";
        assert_eq!(
            by_id,
            [
                (Operation::Read, HttpMethod::Get, path),
                (Operation::Replace, HttpMethod::Put, path),
                (Operation::Update, HttpMethod::Patch, path),
                (Operation::Delete, HttpMethod::Delete, path),
            ]
        );
    }

    #[test]
    fn no_name_can_reach_the_id_path() {
        let set = company_routes();
        let id_item_path = set.id_item_path.unwrap();
        let collection_path = set.collection_path.unwrap();
        let segments = |path: &str| path.split('/').count();
        // `{name}` is one segment, so even a record named `by-id` or `42` stays on the name path.
        assert_eq!(segments(&id_item_path), segments(&set.item_path) + 1);
        assert!(id_item_path.starts_with(&format!("{collection_path}/by-id/")));
    }

    #[test]
    fn link_fields_are_listed_with_their_targets() {
        let set = company_routes();
        assert_eq!(
            set.links,
            [LinkField { field: "default_currency".to_owned(), target: "currency".to_owned() }]
        );
    }

    #[test]
    fn child_record_types_have_no_routes() {
        let row = RecordType::child("row", "Row").section(None, vec![Field::int("n", "N")]);
        assert!(routes(&Schema::new(vec![row]).unwrap()).unwrap().is_empty());
    }
}
