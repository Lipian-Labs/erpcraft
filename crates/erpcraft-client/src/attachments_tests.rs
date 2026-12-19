// SPDX-License-Identifier: AGPL-3.0-only
//! The attachment calls against a server on this machine: a record's files listed by name and
//! by id; an upload's request line with an awkward name encoded in the query, its raw body and
//! headers, its key sent again with the same bytes on a retry and the replay read, and a refusal
//! with its code and key; a file's metadata read and the file deleted; a download's bytes with
//! the type, name and length its headers give, with and without `content-length`, a refusal, and
//! one over its limit refused whether or not it announces its length, while a refusal longer
//! than that limit keeps its code.

use std::time::Duration;

use erpcraft_api::ErrorCode;
use serde_json::json;

use super::*;
use crate::key::IdempotencyKey;
use crate::loopback::{Canned, envelope, listener_and_client, serve};

/// A name with spaces, `&`, `#`, `/`, `+` and a letter beyond ASCII.
const AWKWARD_NAME: &str = "Q3 plan & notes #1/é+.pdf";

/// [`AWKWARD_NAME`] in the query, as the test's server sees it (the request head lower-cased).
const AWKWARD_QUERY: &str = "file_name=q3%20plan%20%26%20notes%20%231%2f%c3%a9%2b.pdf";

/// One retry, after a short wait (the test's server closes its port before its last answer,
/// so nothing depends on the wait's length).
const ONE_RETRY: crate::RetryPolicy = crate::RetryPolicy {
    max_retries: 1,
    base_delay: Duration::from_millis(10),
    max_delay: Duration::from_millis(10),
    max_retry_after: Duration::from_secs(1),
    max_elapsed: Duration::from_secs(60),
};

/// A file's metadata as the server sends it.
fn info(id: i64, file_name: &str) -> serde_json::Value {
    json!({
        "id": id, "name": "0b9c", "file_name": file_name, "size": 9,
        "content_type": "text/plain", "sha256": "ab".repeat(32), "is_private": true,
        "record_type": "company", "record_id": 7
    })
}

/// A `201 Created` carrying file `id`'s metadata, with the extra `headers`.
fn created(id: i64, headers: &str) -> Canned {
    let body = envelope(&info(id, "notes.txt"));
    Canned::Answer { status: "201 Created", headers: headers.to_owned(), body }
}

/// The envelope of a refusal with `code` and `details`.
fn refusal_body(code: &str, details: serde_json::Value) -> String {
    let error = json!({"code": code, "message": "Refused.", "details": details});
    let meta = json!({"request_id": "r7", "cursor": null, "has_more": null});
    json!({"data": null, "error": error, "meta": meta}).to_string()
}

/// A refusal with `code` and `details`.
fn refusal(status: &'static str, code: &str, details: serde_json::Value) -> Canned {
    Canned::Answer { status, headers: String::new(), body: refusal_body(code, details) }
}

/// A download's answer as it is: `200` with `headers` (each ending in `\r\n`) and `body`.
fn download(headers: &str, body: &str) -> Canned {
    Canned::Raw(format!("HTTP/1.1 200 OK\r\nconnection: close\r\n{headers}\r\n{body}"))
}

#[tokio::test(flavor = "current_thread")]
async fn a_records_files_are_listed_by_name_and_by_id() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let files = json!([info(5, "notes.txt"), info(6, "plan.pdf")]);
    let answers = vec![Canned::ok("", envelope(&files)), Canned::ok("", envelope(&json!([])))];
    let server = serve(listener, answers);
    let listed = client.list_attachments("companies", RecordRef::Name("Acme Ltd")).await.unwrap();
    let ids: Vec<i64> = listed.iter().map(|file| file.id).collect();
    assert_eq!(ids, [5, 6]);
    let none = client.list_attachments("companies", RecordRef::Id(7)).await.unwrap();
    assert!(none.is_empty());
    let sent = server.join().unwrap();
    let by_name = "get /api/v1/companies/acme%20ltd/attachments ";
    assert!(sent[0].head.starts_with(by_name), "{sent:?}");
    assert!(sent[1].head.starts_with("get /api/v1/companies/by-id/7/attachments "), "{sent:?}");
    assert!(!sent[0].head.contains("idempotency-key"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn an_upload_sends_the_raw_bytes_with_its_name_encoded_in_the_query() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let server = serve(listener, vec![created(5, "location: /api/v1/files/5\r\n")]);
    let upload = FileUpload::new(AWKWARD_NAME, b"line one\n".to_vec());
    let written = client.attach_file("companies", RecordRef::Name("Acme"), upload).await.unwrap();
    assert_eq!(written.data.id, 5);
    assert!(!written.replayed && written.version.is_none());
    let sent = server.join().unwrap();
    let line = format!("post /api/v1/companies/acme/attachments?{AWKWARD_QUERY} ");
    assert!(sent[0].head.starts_with(&line), "{sent:?}");
    assert!(sent[0].head.contains("content-type: application/octet-stream\r\n"), "{sent:?}");
    assert!(sent[0].head.contains("accept: application/json\r\n"), "{sent:?}");
    let key = written.idempotency_key.unwrap();
    let header = format!("idempotency-key: {}\r\n", key.as_str());
    assert!(sent[0].head.contains(&header), "{sent:?}");
    assert_eq!(sent[0].body, "line one\n");
}

#[tokio::test(flavor = "current_thread")]
async fn an_upload_retried_after_a_503_sends_the_same_key_and_bytes_and_reads_the_replay() {
    let (listener, client) = listener_and_client();
    let client = client.with_retry_policy(ONE_RETRY).with_api_key("acme", "key-1");
    let unavailable = Canned::Answer {
        status: "503 Service Unavailable",
        headers: String::new(),
        body: String::new(),
    };
    let replayed = created(5, "idempotency-replayed: true\r\n");
    let server = serve(listener, vec![unavailable, replayed]);
    let upload = FileUpload::new("notes.txt", b"line one\n".to_vec());
    let written = client.attach_file("companies", RecordRef::Id(7), upload).await.unwrap();
    assert!(written.replayed);
    let sent = server.join().unwrap();
    assert_eq!(sent.len(), 2);
    let key = written.idempotency_key.unwrap();
    let header = format!("idempotency-key: {}\r\n", key.as_str());
    let line = "post /api/v1/companies/by-id/7/attachments?file_name=notes.txt ";
    for each in &sent {
        assert!(each.head.starts_with(line), "{sent:?}");
        assert!(each.head.contains(&header), "{sent:?}");
        assert_eq!(each.body, "line one\n");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_upload_keeps_the_servers_code_and_the_key_it_was_sent_with() {
    let (listener, client) = listener_and_client();
    let key = IdempotencyKey::parse("upload-1").unwrap();
    let client = client.with_api_key("acme", "key-1").with_idempotency_key(key.clone());
    let on_name = json!([{"field": "file_name", "issue": "is not a kind of file taken here"}]);
    let answers = vec![
        refusal("422 Unprocessable Entity", "VALIDATION_FAILED", on_name),
        refusal("413 Payload Too Large", "PAYLOAD_TOO_LARGE", json!([])),
    ];
    let server = serve(listener, answers);
    let mut fields = Vec::new();
    for (status, code) in [(422, ErrorCode::ValidationFailed), (413, ErrorCode::PayloadTooLarge)] {
        let upload = FileUpload::new("run.exe", b"MZ".to_vec());
        let refused = client.attach_file("companies", RecordRef::Name("Acme"), upload).await;
        let error = refused.unwrap_err();
        assert_eq!((error.status(), error.code()), (Some(status), Some(code)));
        assert_eq!(error.idempotency_key(), Some(&key));
        assert!(!error.outcome_unknown(), "{error:?}");
        let ClientError::Api { error: api, .. } = &error else { panic!("{error:?}") };
        fields.extend(api.details.iter().map(|detail| detail.field.clone()));
    }
    assert_eq!(fields, ["file_name"]);
    let sent = server.join().unwrap();
    assert!(sent[0].head.contains("idempotency-key: upload-1\r\n"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_files_metadata_is_read_and_the_file_deleted_by_its_id() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let no_content =
        Canned::Answer { status: "204 No Content", headers: String::new(), body: String::new() };
    let answers = vec![Canned::ok("", envelope(&info(5, "notes.txt"))), no_content];
    let server = serve(listener, answers);
    let file = client.read_file(5).await.unwrap();
    let expected: AttachmentInfo = serde_json::from_value(info(5, "notes.txt")).unwrap();
    assert_eq!(file, expected);
    let deleted = client.delete_file(5).await.unwrap();
    assert!(!deleted.replayed && deleted.version.is_none());
    let sent = server.join().unwrap();
    assert!(sent[0].head.starts_with("get /api/v1/files/5 "), "{sent:?}");
    assert!(!sent[0].head.contains("idempotency-key"), "{sent:?}");
    assert!(sent[1].head.starts_with("delete /api/v1/files/5 "), "{sent:?}");
    let key = deleted.idempotency_key.unwrap();
    assert!(sent[1].head.contains(&format!("idempotency-key: {}\r\n", key.as_str())));
}

#[tokio::test(flavor = "current_thread")]
async fn a_download_gives_the_bytes_with_their_type_name_and_length() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let body = "%PDF-1.7 drawing";
    let length = body.len();
    let disposition = "content-disposition: attachment; filename=\"Caf_ plan.pdf\"; \
                       filename*=UTF-8''Caf%C3%A9%20plan.pdf\r\n";
    let headers =
        format!("content-type: application/pdf\r\ncontent-length: {length}\r\n{disposition}");
    let server = serve(listener, vec![download(&headers, body)]);
    let file = client.download_file(5, DEFAULT_MAX_DOWNLOAD).await.unwrap();
    assert_eq!(file.content, body.as_bytes());
    assert_eq!(file.content_type.as_deref(), Some("application/pdf"));
    assert_eq!(file.file_name.as_deref(), Some("Café plan.pdf"));
    assert_eq!(file.content_length, Some(16));
    let sent = server.join().unwrap();
    assert!(sent[0].head.starts_with("get /api/v1/files/5/content "), "{sent:?}");
    assert!(sent[0].head.contains("accept: */*\r\n"), "{sent:?}");
    assert!(!sent[0].head.contains("idempotency-key"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_download_without_a_length_is_read_to_its_end_and_a_refusal_keeps_its_code() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let unannounced = download("content-type: text/plain\r\n", "no length here");
    let missing = refusal("404 Not Found", "NOT_FOUND", json!([]));
    let server = serve(listener, vec![unannounced, missing]);
    let file = client.download_file(5, DEFAULT_MAX_DOWNLOAD).await.unwrap();
    assert_eq!(file.content, b"no length here");
    assert_eq!((file.content_length, file.file_name), (None, None));
    let refused = client.download_file(6, DEFAULT_MAX_DOWNLOAD).await.unwrap_err();
    assert_eq!((refused.status(), refused.code()), (Some(404), Some(ErrorCode::NotFound)));
    let sent = server.join().unwrap();
    assert!(sent[1].head.starts_with("get /api/v1/files/6/content "), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_download_over_its_limit_is_refused_whether_or_not_it_announces_its_length() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let answers = vec![
        download("content-length: 10\r\n", "0123456789"),
        download("", "0123456789"),
        download("", "0123"),
    ];
    let server = serve(listener, answers);
    for _ in 0..2 {
        let refused = client.download_file(5, 4).await.unwrap_err();
        let over = matches!(refused, ClientError::BodyTooLarge { status: 200, limit: 4, .. });
        assert!(over, "{refused:?}");
        assert!(!refused.outcome_unknown());
    }
    let at_limit = client.download_file(5, 4).await.unwrap();
    assert_eq!(at_limit.content, b"0123");
    server.join().unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn a_refusal_longer_than_the_download_limit_keeps_its_code() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let body = refusal_body("NOT_FOUND", json!([]));
    let head = "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\nconnection: close";
    let unannounced = Canned::Raw(format!("{head}\r\n\r\n{body}"));
    let answers = vec![refusal("404 Not Found", "NOT_FOUND", json!([])), unannounced];
    let server = serve(listener, answers);
    // One byte: the file's limit, far below either refusal's length.
    for _ in 0..2 {
        let refused = client.download_file(6, 1).await.unwrap_err();
        assert!(matches!(refused, ClientError::Api { status: 404, .. }), "{refused:?}");
        assert_eq!(refused.code(), Some(ErrorCode::NotFound));
    }
    server.join().unwrap();
}
