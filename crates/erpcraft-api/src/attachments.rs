// SPDX-License-Identifier: AGPL-3.0-only
//! Attachments as they travel: a record's files are listed and uploaded at
//! `<record path>/attachments` (`GET`, and `POST ?file_name=…` with the file's raw bytes as the
//! body), and one file is read at `/api/v1/files/{id}` ([`AttachmentInfo`]), downloaded at
//! `/api/v1/files/{id}/content` and deleted with `DELETE /api/v1/files/{id}`.
//!
//! The file's own paths are not under `/api/v1/attachments`: the attachment record type's generic
//! routes hold `/api/v1/attachments/{name}` (read only, and only for System Managers), and a
//! `{id}` there would collide with that `{name}`.

use serde::{Deserialize, Serialize};

/// The path segment, after a record's path, of its attachments.
pub const ATTACHMENTS_SEGMENT: &str = "attachments";

/// The collection path of single files; one file is `FILES_PATH/{id}`.
pub const FILES_PATH: &str = "/api/v1/files";

/// The path segment, after a file's path, of its content.
pub const CONTENT_SEGMENT: &str = "content";

/// The query of an upload: the file's name, percent-encoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadQuery {
    /// The name the file is shown and downloaded with; its extension decides, with the content,
    /// what kind of file it is.
    pub file_name: String,
}

/// One attached file, as the API shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInfo {
    /// Its id within the tenant: `/api/v1/files/{id}`.
    pub id: i64,
    /// Its name (a random UUID).
    pub name: String,
    /// The file name the uploader gave.
    pub file_name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its media type, as the server checked it from the name and the content.
    pub content_type: String,
    /// The SHA-256 of its content, 64 lower-case hex digits.
    pub sha256: String,
    /// Whether it is private (every file is, for now: downloads always check the record).
    pub is_private: bool,
    /// The record type of the record it is attached to (`company`).
    pub record_type: String,
    /// The id of that record.
    pub record_id: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attachment_reads_back_as_written() {
        let info = AttachmentInfo {
            id: 3,
            name: "0b9c".to_owned(),
            file_name: "drawing.pdf".to_owned(),
            size: 18,
            content_type: "application/pdf".to_owned(),
            sha256: "ab".repeat(32),
            is_private: true,
            record_type: "company".to_owned(),
            record_id: 1,
        };
        let text = serde_json::to_string(&info).unwrap();
        assert_eq!(serde_json::from_str::<AttachmentInfo>(&text).unwrap(), info);
    }

    #[test]
    fn the_file_paths_stay_clear_of_the_attachment_record_routes() {
        assert!(!FILES_PATH.starts_with("/api/v1/attachments"));
        assert_eq!(FILES_PATH, "/api/v1/files");
    }
}
