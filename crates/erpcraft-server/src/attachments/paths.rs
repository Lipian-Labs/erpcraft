// SPDX-License-Identifier: AGPL-3.0-only
//! Where the attachment routes live: `<record path>/attachments` for every record path by name
//! or by id the route table has (but the attachment record type's own, and a single record
//! type's, which has no id to attach to), and `/api/v1/files/{id}` and its `content` for one file.
//!
//! The file paths are not `/api/v1/attachments/{id}`: the attachment record type's generic routes
//! hold `/api/v1/attachments/{name}` (read and list for System Managers; its writes refused by
//! the record store), and a `{id}` there would collide with that `{name}` in the router.

use erpcraft_api::{ATTACHMENTS_SEGMENT, CONTENT_SEGMENT, FILES_PATH};
use erpcraft_meta::{ItemKey, Operation};

use crate::records::{RouteTable, RouteTarget};

/// The attachment record type: it takes no attachments, and its generic routes are left as they
/// are, refusing every write.
pub(crate) const ATTACHMENT_RECORD_TYPE: &str = "attachment";

/// The path parameter of a file's id.
pub(crate) const FILE_ID_PARAM: &str = "id";

/// The attachments path of every record path that names one record by name or by id and can be
/// read, sorted so the routes mount in a stable order.
pub(crate) fn record_attachment_paths(table: &RouteTable) -> Vec<String> {
    let mut paths: Vec<String> = table
        .iter()
        .filter(|(_, target)| takes_attachments(target))
        .map(|(path, _)| format!("{path}/{ATTACHMENTS_SEGMENT}"))
        .collect();
    paths.sort();
    paths
}

/// The record path an attachments path belongs to (`/api/v1/companies/{name}` for
/// `/api/v1/companies/{name}/attachments`).
pub(crate) fn record_path_of(attachments_path: &str) -> Option<&str> {
    attachments_path.strip_suffix(ATTACHMENTS_SEGMENT).and_then(|path| path.strip_suffix('/'))
}

/// One file's path template: `/api/v1/files/{id}`.
pub(crate) fn file_path() -> String {
    format!("{FILES_PATH}/{{{FILE_ID_PARAM}}}")
}

/// One file's content path template: `/api/v1/files/{id}/content`.
pub(crate) fn content_path() -> String {
    format!("{}/{CONTENT_SEGMENT}", file_path())
}

/// Where file `id` is read: its `Location`.
pub(crate) fn file_location(id: i64) -> String {
    format!("{FILES_PATH}/{id}")
}

/// Whether `target`, a record path, gets attachment routes.
fn takes_attachments(target: &RouteTarget) -> bool {
    let one_record = matches!(target.item_key, Some(ItemKey::Name | ItemKey::Id));
    let readable = target.status_of(Operation::Read).is_some();
    one_record && readable && target.record_type != ATTACHMENT_RECORD_TYPE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> RouteTable {
        RouteTable::build(&erpcraft_core::platform_schema().unwrap()).unwrap()
    }

    #[test]
    fn records_by_name_and_by_id_get_attachment_paths() {
        let paths = record_attachment_paths(&table());
        assert!(paths.contains(&"/api/v1/companies/{name}/attachments".to_owned()));
        assert!(paths.contains(&"/api/v1/companies/by-id/{id}/attachments".to_owned()));
        assert!(paths.contains(&"/api/v1/users/{name}/attachments".to_owned()));
    }

    #[test]
    fn neither_attachments_nor_single_records_nor_collections_get_them() {
        let paths = record_attachment_paths(&table());
        assert!(paths.iter().all(|path| !path.starts_with("/api/v1/attachments/")), "{paths:?}");
        assert!(!paths.contains(&"/api/v1/tenant-settings/attachments".to_owned()));
        assert!(!paths.contains(&"/api/v1/companies/attachments".to_owned()));
    }

    #[test]
    fn no_attachment_path_is_a_record_route() {
        let table = table();
        for path in record_attachment_paths(&table) {
            assert!(table.get(&path).is_none(), "{path} is a record route too");
            let record = record_path_of(&path).unwrap();
            assert!(table.get(record).is_some(), "{record} is not a record route");
        }
        assert!(table.get(&file_path()).is_none() && table.get(&content_path()).is_none());
    }

    #[test]
    fn the_file_paths_and_locations() {
        assert_eq!(file_path(), "/api/v1/files/{id}");
        assert_eq!(content_path(), "/api/v1/files/{id}/content");
        assert_eq!(file_location(42), "/api/v1/files/42");
        let record = record_path_of("/api/v1/companies/{name}/attachments");
        assert_eq!(record, Some("/api/v1/companies/{name}"));
        assert_eq!(record_path_of("/api/v1/companies/{name}"), None);
    }
}
