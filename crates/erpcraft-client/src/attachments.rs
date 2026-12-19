// SPDX-License-Identifier: AGPL-3.0-only
//! The attachment routes on [`Client`]: a record's files are listed and attached at
//! `<record path>/attachments` (`GET`, and `POST ?file_name=…` with the file's raw bytes as the
//! body), one file is read at `/api/v1/files/{id}`, downloaded at `/api/v1/files/{id}/content`
//! and deleted with `DELETE /api/v1/files/{id}` (`erpcraft_api::attachments`).
//!
//! - **Uploads and deletes are writes like a record's.** Each carries one idempotency key for
//!   all its tries (the caller's, through [`Client::with_idempotency_key`], or a fresh one), is
//!   retried only after a failed connection, a `503` or a `429`, and reports an outcome that
//!   may or may not have been applied exactly as a record write does
//!   ([`ClientError::outcome_unknown`]). The server hashes an upload's method, path, query and
//!   the SHA-256 of its body under the key, so a retry (the same bytes, the same name encoded
//!   the same way) is answered from the first try ([`Written::replayed`]) and attaches nothing
//!   twice; the same key with another file or name is refused (`IDEMPOTENCY_KEY_REUSED`). The
//!   server keeps keys per tenant and user, so a write sent again later with a kept key belongs
//!   on a [`crate::BoundClient`], which refuses it, sending nothing, once another sign-in has
//!   replaced the session the first try was signed with.
//! - **An upload's body** is the file's bytes as `application/octet-stream`: the server decides
//!   the file's kind from its name and content, never from `Content-Type`. The name goes in the
//!   query as `file_name`, every byte but RFC 3986's unreserved characters percent-encoded, so
//!   spaces, `&`, `#`, `+`, `/` and any other character reach the server as given (it refuses a
//!   name it does not take, `/` among them, with `VALIDATION_FAILED` naming `file_name`).
//! - **A download is bounded by the caller.** The client's usual answer limit
//!   ([`crate::DEFAULT_MAX_BODY`], 8 MiB) is below the server's largest upload (25 MiB by
//!   default, and configurable), so [`Client::download_file`] takes its own limit
//!   ([`DEFAULT_MAX_DOWNLOAD`] is the server's default), and a file over it is
//!   [`ClientError::BodyTooLarge`]: refused before reading when the answer announces its
//!   length, abandoned as soon as it passes the limit when it does not (in a browser, checked
//!   once read whole). The limit is for the file only: a refusal is read under the client's
//!   usual limit, so its code is kept. The bytes come with the type, name and length the
//!   answer's headers give (in a browser on another origin, the name only from a server that
//!   exposes `Content-Disposition`).

use std::fmt;

use erpcraft_api::{ATTACHMENTS_SEGMENT, AttachmentInfo, CONTENT_SEGMENT, FILES_PATH};
use reqwest::Method;

use crate::client::Client;
use crate::disposition::file_name_of;
use crate::error::ClientError;
use crate::media::{FileHeaders, Media};
use crate::path::{RecordRef, encode, record_path};
use crate::records::Written;
use crate::wire::{decode, decode_content, decode_empty};

/// A download limit that takes any file the server takes by default: 25 MiB, erpcraft-server's
/// default largest upload (erpcraft-files' `DEFAULT_MAX_FILE_SIZE`). A server configured for
/// larger uploads needs a larger limit.
pub const DEFAULT_MAX_DOWNLOAD: usize = 26_214_400;

/// A file to attach to a record ([`Client::attach_file`]).
#[derive(Clone, PartialEq, Eq)]
pub struct FileUpload<'a> {
    /// The name it is shown and downloaded with; its extension decides, with the content, what
    /// kind of file the server takes it for.
    pub file_name: &'a str,
    /// Its bytes, sent as they are.
    pub content: Vec<u8>,
}

impl<'a> FileUpload<'a> {
    /// The file `file_name` holding `content`.
    pub fn new(file_name: &'a str, content: Vec<u8>) -> Self {
        Self { file_name, content }
    }
}

impl fmt::Debug for FileUpload<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileUpload")
            .field("file_name", &self.file_name)
            .field("len", &self.content.len())
            .finish()
    }
}

/// A downloaded file: its bytes and what the answer's headers said about them.
#[derive(Clone, PartialEq, Eq)]
pub struct FileContent {
    /// The file's bytes, whole.
    pub content: Vec<u8>,
    /// Its media type (`Content-Type`), the kind the server checked it to be at upload.
    pub content_type: Option<String>,
    /// Its name, from `Content-Disposition` (`filename*`, else `filename`); `None` when the
    /// answer named none. The uploader's name: check it before saving a file under it.
    pub file_name: Option<String>,
    /// The length `Content-Length` announced, which the bytes then are exactly (an answer cut
    /// short is [`ClientError::BodyUnread`]); `None` when the answer announced none.
    pub content_length: Option<u64>,
}

impl fmt::Debug for FileContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FileContent")
            .field("len", &self.content.len())
            .field("content_type", &self.content_type)
            .field("file_name", &self.file_name)
            .field("content_length", &self.content_length)
            .finish()
    }
}

impl Client {
    /// The files attached to a record, oldest first, all at once
    /// (`GET /api/v1/<path>/<name>/attachments` or `/by-id/<id>/attachments`). `record_type` is
    /// the path the server routes the record type by (`companies`), as for [`Client::list`],
    /// not the record type's name an [`AttachmentInfo`] carries (`company`).
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`], [`ClientError::NotSignedIn`], and the server's refusals
    /// ([`ClientError::Api`]: `NOT_FOUND` for a record the caller may not read or that does not
    /// exist, `ATTACHMENTS_NOT_CONFIGURED` from a server with no file store).
    pub async fn list_attachments(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Vec<AttachmentInfo>, ClientError> {
        let path = attachments_path(record_type, record)?;
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        Ok(decode::<Vec<AttachmentInfo>>(self.exchange_record(call).await?)?.data)
    }

    /// Attaches `upload` to a record (`POST <record path>/attachments?file_name=…`, the bytes
    /// as the body), which needs Write on it; gives the file's metadata as stored. `record_type`
    /// as for [`Client::list_attachments`]. The bytes are sent again whole on each retry; a
    /// large file over a slow link may need a longer timeout ([`Client::with_timeout`]). To
    /// send it again later with the key a failed try gave back, use a [`crate::BoundClient`]
    /// bound before the first try: on this client the resend is signed with whatever session it
    /// holds then, and under another user or tenant the server takes the key as new.
    ///
    /// # Errors
    /// As [`Client::list_attachments`], and: `VALIDATION_FAILED` for a name or a kind of file
    /// the server does not take (its detail names `file_name`), `PAYLOAD_TOO_LARGE` (`413`)
    /// for a file over the server's largest upload, `FORBIDDEN` for a record the caller may
    /// read but not change, `IDEMPOTENCY_KEY_REUSED` for a kept key sent with another file. A
    /// server that refuses an oversized body before it has read it may close the connection
    /// while the bytes are still being sent; that reads as [`ClientError::Transport`], whose
    /// outcome is unknown.
    pub async fn attach_file(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
        upload: FileUpload<'_>,
    ) -> Result<Written<AttachmentInfo>, ClientError> {
        let collection = attachments_path(record_type, record)?;
        let path = format!("{collection}?file_name={}", encode(upload.file_name));
        let call = self.call(Method::POST, &path, (self.signed()?, Some(upload.content)));
        let answer = self.exchange_record_as(call, Media::FILE_UPLOAD).await?;
        let reply = decode::<AttachmentInfo>(answer)?;
        let (replayed, idempotency_key) = (reply.replayed, reply.key);
        Ok(Written { data: reply.data, replayed, version: None, idempotency_key })
    }

    /// One file's metadata (`GET /api/v1/files/{id}`), which needs Read on its record.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`], and the server's refusals ([`ClientError::Api`]:
    /// `NOT_FOUND` for a file the caller may not read or that does not exist,
    /// `ATTACHMENTS_NOT_CONFIGURED`).
    pub async fn read_file(&self, file: i64) -> Result<AttachmentInfo, ClientError> {
        let call = self.call(Method::GET, &file_path(file), (self.signed()?, None));
        Ok(decode::<AttachmentInfo>(self.exchange_record(call).await?)?.data)
    }

    /// A file's bytes (`GET /api/v1/files/{id}/content`), at most `max_bytes` of them
    /// ([`DEFAULT_MAX_DOWNLOAD`] takes any file a server with the default settings takes), with
    /// the type, name and length its answer's headers give. The whole file is held in memory.
    /// Retried as any read.
    ///
    /// # Errors
    /// As [`Client::read_file`]; [`ClientError::BodyTooLarge`] (status `200`, the limit) for a
    /// file over `max_bytes`, nothing kept of it. A refusal is read under the client's own limit
    /// ([`Client::with_max_body`]), not `max_bytes`, so its code is kept however small that is.
    pub async fn download_file(
        &self,
        file: i64,
        max_bytes: usize,
    ) -> Result<FileContent, ClientError> {
        let path = format!("{}/{CONTENT_SEGMENT}", file_path(file));
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        let limited = self.with_success_body_limit(max_bytes);
        let answer = limited.exchange_record_as(call, Media::FILE_DOWNLOAD).await?;
        let answer = decode_content(answer)?;
        let FileHeaders { content_type, disposition, content_length } = answer.file;
        let file_name = disposition.as_deref().and_then(file_name_of);
        Ok(FileContent { content: answer.body, content_type, file_name, content_length })
    }

    /// Deletes a file (`DELETE /api/v1/files/{id}`), which needs Write on its record. A success,
    /// or its replay, means the file is deleted for every reader: it is no longer listed, read
    /// or downloaded. It does not mean its bytes are erased from the store: the server queues
    /// them for its sweep, which is off unless the server switches it on, runs after the answer
    /// and may fail and leave them queued (erpcraft-server's README, "The sweep"). A delete sent
    /// again later with a kept key belongs on a [`crate::BoundClient`], as for
    /// [`Client::attach_file`].
    ///
    /// # Errors
    /// As [`Client::read_file`]; `FORBIDDEN` for a file the caller may read but not delete.
    pub async fn delete_file(&self, file: i64) -> Result<Written<()>, ClientError> {
        let call = self.call(Method::DELETE, &file_path(file), (self.signed()?, None));
        let reply = decode_empty(self.exchange_record(call).await?)?;
        let (replayed, idempotency_key) = (reply.replayed, reply.key);
        Ok(Written { data: (), replayed, version: None, idempotency_key })
    }
}

/// The path of a record's attachments.
fn attachments_path(record_type: &str, record: RecordRef<'_>) -> Result<String, ClientError> {
    Ok(format!("{}/{ATTACHMENTS_SEGMENT}", record_path(record_type, record)?))
}

/// The path of file `id`.
fn file_path(id: i64) -> String {
    format!("{FILES_PATH}/{id}")
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "attachments_tests.rs"]
mod attachments_tests;
