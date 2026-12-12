// SPDX-License-Identifier: AGPL-3.0-only
//! A file as the API sends it: its metadata ([`wire`]), and its content as a download
//! ([`content_response`]) with the media type it was checked to be, its length, and a
//! `Content-Disposition: attachment` naming the file per RFC 6266, with the UTF-8 name in
//! `filename*` (RFC 8187, which replaced RFC 5987) and an ASCII stand-in in `filename` for old
//! clients. The edge layer adds the security headers every response carries (`nosniff` among
//! them, so a browser never runs a file as another type than it says).

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use erpcraft_api::AttachmentInfo;
use erpcraft_files::{Attachment, Download};

/// The media type sent if a stored one can't be a header (the database checks its shape, so
/// never in practice).
const OCTET_STREAM: &str = "application/octet-stream";

/// The disposition sent if the file name can't be a header (it is always ASCII, so never).
const BARE_ATTACHMENT: &str = "attachment";

/// What stands in the ASCII `filename` for a character it can't carry.
const ASCII_STAND_IN: char = '_';

/// `attachment` as the API shows it.
pub(crate) fn wire(attachment: &Attachment) -> AttachmentInfo {
    AttachmentInfo {
        id: attachment.id,
        name: attachment.name.clone(),
        file_name: attachment.file_name.clone(),
        size: attachment.size,
        content_type: attachment.content_type.clone(),
        sha256: attachment.digest.as_str().to_owned(),
        is_private: attachment.is_private,
        record_type: attachment.record_type.clone(),
        record_id: attachment.record_id,
    }
}

/// The download of `download`: its bytes, `200`, with its type, length and disposition.
pub(crate) fn content_response(download: Download) -> Response {
    let Download { attachment, content } = download;
    let content_type = HeaderValue::from_str(&attachment.content_type)
        .unwrap_or_else(|_| HeaderValue::from_static(OCTET_STREAM));
    let disposition = HeaderValue::from_str(&content_disposition(&attachment.file_name))
        .unwrap_or_else(|_| HeaderValue::from_static(BARE_ATTACHMENT));
    let length = HeaderValue::from(content.len());
    let mut response = (StatusCode::OK, content).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::CONTENT_LENGTH, length);
    headers.insert(header::CONTENT_DISPOSITION, disposition);
    response
}

/// `attachment; filename="<ASCII stand-in>"; filename*=UTF-8''<percent-encoded name>`.
pub(crate) fn content_disposition(file_name: &str) -> String {
    format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        ascii_stand_in(file_name),
        percent_encode(file_name)
    )
}

/// `file_name` with every character a quoted string can't safely carry (outside visible ASCII
/// and space, or `"` and `\`) replaced by [`ASCII_STAND_IN`].
fn ascii_stand_in(file_name: &str) -> String {
    file_name
        .chars()
        .map(|character| {
            let plain = character == ' ' || character.is_ascii_graphic();
            if plain && character != '"' && character != '\\' { character } else { ASCII_STAND_IN }
        })
        .collect()
}

/// `file_name`'s UTF-8 bytes, each one outside RFC 8187's `attr-char` percent-encoded.
fn percent_encode(file_name: &str) -> String {
    let mut encoded = String::with_capacity(file_name.len());
    for byte in file_name.bytes() {
        if is_attr_char(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&hex::encode_upper([byte]));
        }
    }
    encoded
}

/// RFC 8187's `attr-char`: letters, digits and [`ATTR_PUNCTUATION`].
fn is_attr_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || ATTR_PUNCTUATION.contains(&byte)
}

/// The punctuation RFC 8187's `attr-char` allows unencoded.
const ATTR_PUNCTUATION: &[u8] = b"!#$&+-.^_`|~";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_name_is_the_same_in_both_parameters() {
        let expected = "attachment; filename=\"drawing-1.pdf\"; filename*=UTF-8''drawing-1.pdf";
        assert_eq!(content_disposition("drawing-1.pdf"), expected);
    }

    #[test]
    fn spaces_and_non_ascii_are_percent_encoded_as_utf_8() {
        // "é" is C3 A9 in UTF-8; a space is 20.
        let expected =
            "attachment; filename=\"Caf_ plan.pdf\"; filename*=UTF-8''Caf%C3%A9%20plan.pdf";
        assert_eq!(content_disposition("Café plan.pdf"), expected);
    }

    #[test]
    fn quotes_and_backslashes_never_reach_the_quoted_name() {
        assert_eq!(ascii_stand_in("a\"b\\c"), "a_b_c");
        assert_eq!(percent_encode("a\"b"), "a%22b");
        assert_eq!(percent_encode("50%;x"), "50%25%3Bx");
    }
}
