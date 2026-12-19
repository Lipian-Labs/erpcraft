// SPDX-License-Identifier: AGPL-3.0-only
//! The media types a call sends and asks for ([`Media`]), and the headers of an answer that
//! describe a file rather than an envelope ([`FileHeaders`]). Every route but the attachment
//! routes speaks JSON both ways; an upload sends a file's raw bytes, and a download asks for
//! whatever the file is.

use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, HeaderMap, HeaderName};

/// The type of every envelope sent and asked for.
pub(crate) const JSON: &str = "application/json";

/// The type an upload's raw bytes are sent as: the server decides the file's kind from its
/// name and content, never from `Content-Type` (erpcraft-server's `attachments/upload.rs`).
const OCTET_STREAM: &str = "application/octet-stream";

/// Any type: what a download asks for, the file being whatever kind it was checked to be.
const ANY: &str = "*/*";

/// What a call asks for (`Accept`) and, when it has a body, what the body is (`Content-Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Media {
    /// The `Accept` header.
    pub(crate) accept: &'static str,
    /// The `Content-Type` header, sent only with a body.
    pub(crate) content_type: &'static str,
}

impl Media {
    /// JSON both ways: every route but the attachment routes' upload and download.
    pub(crate) const JSON: Self = Self { accept: JSON, content_type: JSON };
    /// An upload: the file's raw bytes, answered with an envelope.
    pub(crate) const FILE_UPLOAD: Self = Self { accept: JSON, content_type: OCTET_STREAM };
    /// A download: no body, answered with the file (or, refused, an envelope).
    pub(crate) const FILE_DOWNLOAD: Self = Self { accept: ANY, content_type: JSON };
}

/// The headers of an answer that describe a file, as text (`None` when absent or not visible
/// ASCII), read for every answer and used only by a download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileHeaders {
    /// `Content-Type`.
    pub(crate) content_type: Option<String>,
    /// `Content-Disposition`.
    pub(crate) disposition: Option<String>,
    /// The body's length as `Content-Length` announced it; `None` without one.
    pub(crate) content_length: Option<u64>,
}

impl FileHeaders {
    /// The file headers of an answer with `headers`, whose announced length is `content_length`.
    pub(crate) fn of(headers: &HeaderMap, content_length: Option<u64>) -> Self {
        let text = |name: HeaderName| {
            headers.get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
        };
        let (content_type, disposition) = (text(CONTENT_TYPE), text(CONTENT_DISPOSITION));
        Self { content_type, disposition, content_length }
    }
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;

    use super::*;

    #[test]
    fn a_files_headers_are_read_as_text_and_the_rest_left_out() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
        let not_ascii = HeaderValue::from_bytes(b"attachment; \xff").unwrap();
        headers.insert(CONTENT_DISPOSITION, not_ascii);
        let read = FileHeaders::of(&headers, Some(18));
        assert_eq!(read.content_type.as_deref(), Some("application/pdf"));
        assert_eq!((read.disposition, read.content_length), (None, Some(18)));
        assert_eq!(FileHeaders::of(&HeaderMap::new(), None), FileHeaders::default());
    }
}
