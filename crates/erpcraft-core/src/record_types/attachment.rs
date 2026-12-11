// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.json,
// frappe/core/doctype/file/file.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Attachment: a file attached to one record, Frappe's File with only what attaching needs (#64).
//!
//! - `attached_to_record_type` and `attached_to_id` name the record (Frappe's
//!   `attached_to_doctype` and `attached_to_name`; ERPCraft's records are keyed by id). The link
//!   is polymorphic, so no foreign key can hold it. The database holds it instead
//!   (`20261215100000_attachments.sql`): an insert is refused unless the record exists, and locks
//!   it as a foreign key would, and deleting a record deletes its attachment rows, through a
//!   trigger every record table carries. A record type whose table lacks that trigger takes no
//!   attachments.
//! - `file_name` is the name the user gave, checked at the boundary (`erpcraft-files`) and by the
//!   database; it is never used as a path. `file_size` is in bytes, `content_type` is the type
//!   the content was checked to be, and `sha256` is the lower-case hex SHA-256 of the content
//!   (Frappe's `content_hash` is an MD5).
//! - `storage_key` is where the content lives: derived from the tenant and the digest, never from
//!   the file name, so one tenant's identical files share one stored copy and two tenants never
//!   do. The database checks it is exactly that.
//! - `is_private` defaults to true (Frappe's default is false). Nothing is public yet: downloads
//!   always check that the user may read the record, whatever the flag says.
//! - Named by the server with a random UUID (Frappe names a File by a random hash).
//! - Left out: folders (`folder`, `is_folder`, `is_home_folder`, `is_attachments_folder`),
//!   `file_url`, thumbnails, `attached_to_field`, `file_type` (the content type says it) and the
//!   Dropbox and Google Drive flags.
//! - Rules: the System Manager may read, report and delete attachment rows through the generic
//!   record API. Nobody creates or changes them there: uploads go through `erpcraft-files`, which
//!   checks the content and asks whether the user may write the record (Frappe's
//!   `has_permission` for File asks the same of the attached document).

use erpcraft_meta::PermissionType::{Delete, Read, Report};
use erpcraft_meta::{Field, FieldKind, NamingRule, PermissionRule, RecordType};

use crate::permissions::SYSTEM_MANAGER_ROLE;
use crate::record_types::permission_rule::RECORD_TYPE_NAME_LENGTH;

/// Length of the `sha256` field: 32 bytes as hexadecimal digits.
const SHA256_HEX_LENGTH: u16 = 64;

/// The Attachment record type.
pub fn attachment() -> RecordType {
    let attached_to = Field::new(
        "attached_to_record_type",
        "Attached To Record Type",
        FieldKind::Data { max_length: RECORD_TYPE_NAME_LENGTH },
    );
    let sha256 = Field::new("sha256", "SHA-256", FieldKind::Data { max_length: SHA256_HEX_LENGTH });
    RecordType::standalone("attachment", "Attachment", NamingRule::Custom)
        .section(
            None,
            vec![
                Field::data("file_name", "File Name").required().read_only().in_list_view(),
                Field::check("is_private", "Is Private", true).in_list_view(),
            ],
        )
        .section(
            Some("Content"),
            vec![
                Field::int("file_size", "File Size").required().read_only().in_list_view(),
                Field::data("content_type", "Content Type").required().read_only(),
                sha256.required().read_only(),
                Field::data("storage_key", "Storage Key").required().read_only(),
            ],
        )
        .section(
            Some("Attached To"),
            vec![
                attached_to.required().read_only().in_list_view(),
                Field::int("attached_to_id", "Attached To Id").required().read_only(),
            ],
        )
        .permission(PermissionRule::new(SYSTEM_MANAGER_ROLE, &[Read, Delete, Report]))
}

#[cfg(test)]
mod tests {
    use erpcraft_meta::PermissionType::{Create, Write};

    use super::*;

    #[test]
    fn is_private_by_default() {
        let record_type = attachment();
        let field = record_type.field("is_private").unwrap();
        assert_eq!(field.kind, FieldKind::Check { default: true });
    }

    #[test]
    fn nobody_creates_or_writes_attachments_through_the_record_api() {
        for rule in &attachment().permissions {
            for kind in [Create, Write] {
                assert!(!rule.permissions.contains(kind), "{} may {}", rule.role, kind.as_str());
            }
        }
    }
}
