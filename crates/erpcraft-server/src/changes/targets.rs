// SPDX-License-Identifier: AGPL-3.0-only
//! What a subscription watches: [`FeedRoutes`] turns the route path a client names
//! (`companies`) into the record type the audit log names (`company`), from the same
//! `erpcraft_meta::routes` the record routes are mounted from, with the fields a list
//! subscription may filter on; [`Watch`] is a resolved target, matched against each row (and
//! its path is the one events name).

use std::collections::{BTreeSet, HashMap};

use erpcraft_api::Target;
use erpcraft_meta::{API_PREFIX, FieldKind, RecordType, Schema, routes};

use super::filter::{BadFilter, Filter, check_filters};
use super::row::FeedRow;
use crate::app::StartError;

/// One record type the feed can name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RouteEntry {
    /// Its name in the schema.
    record_type: String,
    /// Whether it is a single record type (one record per tenant, no id).
    single: bool,
    /// The fields a list subscription may filter on: every field but table fields and
    /// sensitive ones.
    filterable: BTreeSet<String>,
}

/// Route paths to record types, for every record type with routes.
#[derive(Debug, Default)]
pub(crate) struct FeedRoutes {
    by_path: HashMap<String, RouteEntry>,
}

/// A target that names a record type the feed knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Watch {
    /// The record type's route path, as the client named it.
    pub(crate) path: String,
    /// The record type's name in the schema.
    pub(crate) record_type: String,
    /// Whether the record type is a single one.
    pub(crate) single: bool,
    /// One record only, by id; `None` for every record of the type.
    pub(crate) record_id: Option<i64>,
    /// A list subscription's filters, checked; empty for every other.
    pub(crate) filters: Vec<Filter>,
}

/// Why a target can't be watched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unwatchable {
    /// No record type has this route path.
    UnknownPath,
    /// A single record type's one record has no id; its record type is watched instead.
    SingleRecord,
    /// A single record type has no list; its record type is watched instead.
    SingleList,
    /// A list's filters were refused.
    BadFilter(BadFilter),
}

impl FeedRoutes {
    /// The route paths of `schema`'s record types: each collection's path, or a single record
    /// type's one path, without the `/api/v1/` prefix.
    ///
    /// # Errors
    /// [`StartError::Schema`] if the routes can't be described, [`StartError::BadRoute`] if a
    /// path is outside the API prefix or names two record types.
    pub(crate) fn build(schema: &Schema) -> Result<Self, StartError> {
        let mut table = Self::default();
        for set in routes(schema).map_err(StartError::Schema)? {
            let single = set.collection_path.is_none();
            let full = set.collection_path.as_deref().unwrap_or(&set.item_path);
            let path = route_path(full)
                .ok_or_else(|| StartError::BadRoute(format!("{full}: outside {API_PREFIX}")))?;
            let definition = schema.get(&set.record_type);
            let filterable = definition.map(filterable_fields).unwrap_or_default();
            let entry = RouteEntry { record_type: set.record_type.clone(), single, filterable };
            if table.by_path.insert(path.to_owned(), entry).is_some() {
                return Err(StartError::BadRoute(format!("{full}: two record types")));
            }
        }
        Ok(table)
    }

    /// The record type `target` watches.
    ///
    /// # Errors
    /// [`Unwatchable`] for an unknown path, one record or a list of a single record type, or a
    /// list's filters refused.
    pub(crate) fn resolve(&self, target: &Target) -> Result<Watch, Unwatchable> {
        let entry = self.by_path.get(target.path()).ok_or(Unwatchable::UnknownPath)?;
        let (record_id, filters) = match target {
            Target::RecordType { .. } => (None, Vec::new()),
            Target::Record { .. } if entry.single => return Err(Unwatchable::SingleRecord),
            Target::Record { record_id, .. } => (Some(*record_id), Vec::new()),
            Target::List { .. } if entry.single => return Err(Unwatchable::SingleList),
            Target::List { filters, .. } => {
                let checked = check_filters(filters, &entry.filterable);
                (None, checked.map_err(Unwatchable::BadFilter)?)
            }
        };
        Ok(Watch {
            path: target.path().to_owned(),
            record_type: entry.record_type.clone(),
            single: entry.single,
            record_id,
            filters,
        })
    }
}

impl Watch {
    /// Whether `row` of `tenant` is one this target watches.
    pub(crate) fn matches(&self, tenant: i64, row: &FeedRow) -> bool {
        row.tenant_id == tenant
            && row.record_type == self.record_type
            && self.record_id.is_none_or(|id| id == row.record_id)
    }
}

/// The fields of `record_type` a list may filter on: not a table field, not a sensitive one.
fn filterable_fields(record_type: &RecordType) -> BTreeSet<String> {
    record_type
        .fields()
        .filter(|field| !field.sensitive && !matches!(field.kind, FieldKind::Table { .. }))
        .map(|field| field.name.clone())
        .collect()
}

/// `full` without the API prefix and its slash (`/api/v1/companies` is `companies`).
fn route_path(full: &str) -> Option<&str> {
    full.strip_prefix(API_PREFIX)?.strip_prefix('/').filter(|path| !path.is_empty())
}

#[cfg(test)]
mod tests {
    use erpcraft_api::Operation;

    use super::*;
    use crate::changes::cursor::Position;

    fn feed_routes() -> FeedRoutes {
        FeedRoutes::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    fn row(tenant_id: i64, record_type: &str, record_id: i64) -> FeedRow {
        FeedRow {
            position: Position { txid: 5, id: 1 },
            tenant_id,
            record_type: record_type.to_owned(),
            record_id,
            operation: Operation::Change,
            fields: Vec::new(),
            at: "2026-12-11T10:00:00Z".to_owned(),
        }
    }

    #[test]
    fn a_route_path_names_its_record_type() {
        let routes = feed_routes();
        let watch = routes.resolve(&Target::RecordType { path: "companies".to_owned() }).unwrap();
        assert_eq!((watch.record_type.as_str(), watch.single), ("company", false));
        assert_eq!(watch.path, "companies");
        let settings = Target::RecordType { path: "tenant-settings".to_owned() };
        assert!(routes.resolve(&settings).unwrap().single);
    }

    #[test]
    fn unknown_paths_and_one_record_of_a_single_type_are_refused() {
        let routes = feed_routes();
        for path in ["company", "api/v1/companies", "", "companies/by-id/1"] {
            let target = Target::RecordType { path: path.to_owned() };
            assert_eq!(routes.resolve(&target), Err(Unwatchable::UnknownPath), "{path}");
        }
        let one = Target::Record { path: "tenant-settings".to_owned(), record_id: 1 };
        assert_eq!(routes.resolve(&one), Err(Unwatchable::SingleRecord));
    }

    #[test]
    fn a_list_names_its_record_type_with_its_filters_checked() {
        let routes = feed_routes();
        let filters = vec![erpcraft_api::FieldFilter::eq("tax_id", "OPEN")];
        let list = Target::List { path: "companies".to_owned(), filters };
        let watch = routes.resolve(&list).unwrap();
        assert_eq!((watch.record_type.as_str(), watch.record_id), ("company", None));
        assert_eq!(watch.filters.len(), 1);
        let roles = vec![erpcraft_api::FieldFilter::eq("roles", "x")];
        let table = Target::List { path: "users".to_owned(), filters: roles };
        assert_eq!(routes.resolve(&table), Err(Unwatchable::BadFilter(BadFilter::Field)));
        let settings = Target::List { path: "tenant-settings".to_owned(), filters: Vec::new() };
        assert_eq!(routes.resolve(&settings), Err(Unwatchable::SingleList));
        let unknown = Target::List { path: "no-such-things".to_owned(), filters: Vec::new() };
        assert_eq!(routes.resolve(&unknown), Err(Unwatchable::UnknownPath));
    }

    #[test]
    fn a_watch_matches_its_tenant_type_and_record_only() {
        let routes = feed_routes();
        let all = routes.resolve(&Target::RecordType { path: "companies".to_owned() }).unwrap();
        let one =
            routes.resolve(&Target::Record { path: "companies".to_owned(), record_id: 3 }).unwrap();
        assert!(all.matches(1, &row(1, "company", 3)) && all.matches(1, &row(1, "company", 4)));
        assert!(one.matches(1, &row(1, "company", 3)));
        assert!(!one.matches(1, &row(1, "company", 4)));
        assert!(!all.matches(1, &row(2, "company", 3)), "another tenant's row");
        assert!(!all.matches(1, &row(1, "currency", 3)), "another record type's row");
    }

    #[test]
    fn a_path_outside_the_prefix_has_no_route_path() {
        assert_eq!(route_path("/api/v1/companies"), Some("companies"));
        assert_eq!(route_path("/api/v1/"), None);
        assert_eq!(route_path("/other/companies"), None);
    }
}
