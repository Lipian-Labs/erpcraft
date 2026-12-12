// SPDX-License-Identifier: AGPL-3.0-only
//! [`RouteTable`]: the routes of `erpcraft_meta::routes`, keyed by path template, built once at
//! start. A handler finds its record type, how the path names a record, and its success status
//! here from the matched path; no code knows any one record type.

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::StatusCode;
use erpcraft_api::HISTORY_SEGMENT;
use erpcraft_meta::{ItemKey, Operation, Route, RouteSet, Schema, routes};

use crate::app::StartError;
use crate::users::is_replaced;

/// What one path of the API serves.
#[derive(Debug)]
pub(crate) struct RouteTarget {
    /// The record type, by name.
    pub(crate) record_type: String,
    /// How the path names one record; `None` for a collection path.
    pub(crate) item_key: Option<ItemKey>,
    /// The record type's path of one record by name (`.../{name}`), for `Location`.
    pub(crate) item_path: String,
    /// The record type's path of one record by id (`.../by-id/{id}`), if it has ids.
    pub(crate) id_item_path: Option<String>,
    /// The operations on this path and the status each answers with on success.
    operations: Vec<(Operation, StatusCode)>,
}

impl RouteTarget {
    /// The success status of `operation` on this path, if the path serves it.
    pub(crate) fn status_of(&self, operation: Operation) -> Option<StatusCode> {
        self.operations.iter().find(|(served, _)| *served == operation).map(|(_, status)| *status)
    }

    /// The operations this path serves.
    pub(crate) fn operations(&self) -> impl Iterator<Item = Operation> + '_ {
        self.operations.iter().map(|(operation, _)| *operation)
    }
}

/// Every API path of the schema's record types.
#[derive(Debug)]
pub(crate) struct RouteTable {
    targets: HashMap<String, Arc<RouteTarget>>,
    /// The history path of each readable path of one record, by name, by id or a single record
    /// type's (`<item path>/history`), and the item path's target.
    histories: HashMap<String, Arc<RouteTarget>>,
}

impl RouteTable {
    /// The table of `schema`'s routes, but for the generic operations the user routes replace
    /// (`crate::users`, the create of users).
    ///
    /// # Errors
    /// [`StartError::Schema`] if the routes can't be described, [`StartError::BadRoute`] if two
    /// routes share a path and method, a path serves two record types, or a status is not one.
    pub(crate) fn build(schema: &Schema) -> Result<Self, StartError> {
        let mut targets: HashMap<String, RouteTarget> = HashMap::new();
        for set in routes(schema).map_err(StartError::Schema)? {
            for route in &set.routes {
                if is_replaced(&set.record_type, route.operation) {
                    continue;
                }
                let target =
                    targets.entry(route.path.clone()).or_insert_with(|| new_target(&set, route));
                add_route(target, route)?;
            }
        }
        let targets: HashMap<String, Arc<RouteTarget>> =
            targets.into_iter().map(|(path, target)| (path, Arc::new(target))).collect();
        let histories = histories_of(&targets)?;
        Ok(Self { targets, histories })
    }

    /// What `path` (a template, as matched) serves: a record path's target, or for a history
    /// path, the target of the record path it belongs to.
    pub(crate) fn get(&self, path: &str) -> Option<&Arc<RouteTarget>> {
        self.targets.get(path).or_else(|| self.histories.get(path))
    }

    /// Every record path template and what it serves, to mount.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &RouteTarget)> {
        self.targets.iter().map(|(path, target)| (path.as_str(), target.as_ref()))
    }

    /// Every history path template, to mount.
    pub(crate) fn history_paths(&self) -> impl Iterator<Item = &str> {
        self.histories.keys().map(String::as_str)
    }
}

/// The history path of every record path that reads one record: by name, by id, or a single
/// record type's one record (whose audit rows are keyed by the tenant).
fn histories_of(
    targets: &HashMap<String, Arc<RouteTarget>>,
) -> Result<HashMap<String, Arc<RouteTarget>>, StartError> {
    let mut histories = HashMap::new();
    for (path, target) in targets {
        let one_record = target.item_key.is_some();
        if !one_record || target.status_of(Operation::Read).is_none() {
            continue;
        }
        let history = format!("{path}/{HISTORY_SEGMENT}");
        if targets.contains_key(&history) {
            return Err(StartError::BadRoute(format!("GET {history}: a record route has it")));
        }
        histories.insert(history, Arc::clone(target));
    }
    Ok(histories)
}

fn new_target(set: &RouteSet, route: &Route) -> RouteTarget {
    RouteTarget {
        record_type: set.record_type.clone(),
        item_key: route.item_key,
        item_path: set.item_path.clone(),
        id_item_path: set.id_item_path.clone(),
        operations: Vec::new(),
    }
}

fn add_route(target: &mut RouteTarget, route: &Route) -> Result<(), StartError> {
    let bad = |why: &str| StartError::BadRoute(format!("{:?} {}: {why}", route.method, route.path));
    if target.operations().any(|served| served.method() == route.method) {
        return Err(bad("two routes share it"));
    }
    if target.item_key != route.item_key {
        return Err(bad("it names records in two ways"));
    }
    let status = StatusCode::from_u16(route.success_status).map_err(|_| bad("bad status"))?;
    target.operations.push((route.operation, status));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> RouteTable {
        RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    #[test]
    fn company_paths_name_their_record_type_and_key() {
        let table = table();
        let collection = table.get("/api/v1/companies").unwrap();
        assert_eq!((collection.record_type.as_str(), collection.item_key), ("company", None));
        assert_eq!(collection.status_of(Operation::Create), Some(StatusCode::CREATED));
        assert_eq!(collection.item_path, "/api/v1/companies/{name}");
        let by_name = table.get("/api/v1/companies/{name}").unwrap();
        assert_eq!(by_name.item_key, Some(ItemKey::Name));
        assert_eq!(by_name.status_of(Operation::Delete), Some(StatusCode::NO_CONTENT));
        let by_id = table.get("/api/v1/companies/by-id/{id}").unwrap();
        assert_eq!(by_id.item_key, Some(ItemKey::Id));
        assert_eq!(by_id.status_of(Operation::Create), None);
    }

    #[test]
    fn records_by_name_by_id_and_a_single_record_have_a_history_path_and_collections_none() {
        let table = table();
        let by_name = table.get("/api/v1/companies/{name}/history").unwrap();
        assert_eq!(
            (by_name.record_type.as_str(), by_name.item_key),
            ("company", Some(ItemKey::Name))
        );
        let by_id = table.get("/api/v1/companies/by-id/{id}/history").unwrap();
        assert_eq!(by_id.item_key, Some(ItemKey::Id));
        let single = table.get("/api/v1/tenant-settings/history").unwrap();
        assert_eq!(
            (single.record_type.as_str(), single.item_key),
            ("tenant_settings", Some(ItemKey::Single))
        );
        assert!(table.get("/api/v1/companies/history").is_none());
        assert!(table.history_paths().all(|path| path.ends_with("/history")));
        assert!(table.history_paths().all(|path| table.iter().all(|(other, _)| other != path)));
    }

    #[test]
    fn a_single_record_type_has_one_path_read_and_replaced() {
        let table = table();
        let (_, single) =
            table.iter().find(|(_, target)| target.item_key == Some(ItemKey::Single)).unwrap();
        let operations: Vec<Operation> = single.operations().collect();
        assert!(operations.contains(&Operation::Read) && operations.contains(&Operation::Replace));
        assert_eq!(operations.len(), 2);
    }
}
