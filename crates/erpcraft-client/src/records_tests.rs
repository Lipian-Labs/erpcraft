// SPDX-License-Identifier: AGPL-3.0-only
//! The record calls' versions and write safety, against a server on this machine: a read gives
//! the `ETag`'s version, a write states it in `If-Match` (by name, by id, on a single record),
//! a stale version comes back as `PRECONDITION_FAILED` with the write's key, and a write whose
//! answer was lost is an unknown outcome that keeps its key, as is one whose retry found no
//! server after a `503`; and a typed write that states the version read sends back the link ids
//! read with it (`crate::links`), one that states none does not, and one after two reads at
//! that version that disagree on a link's id is refused with nothing sent (#93).

use std::time::Duration;

use erpcraft_api::ErrorCode;
use serde_json::json;

use super::*;
use crate::loopback::{Canned, closed_base, envelope, listener_and_client, serve};

const ETAG_V1: &str = "etag: \"1765612345678901\"\r\n";
const ETAG_V2: &str = "etag: \"1765612345678902\"\r\n";

fn version(token: &str) -> RecordVersion {
    RecordVersion::new(token).unwrap()
}

fn acme() -> Record {
    json!({"name": "Acme", "abbr": "AC"}).as_object().cloned().unwrap()
}

fn stale() -> Canned {
    let error = json!({"code": "PRECONDITION_FAILED", "message": "Read it again.",
        "details": []});
    let meta = json!({"request_id": "r9", "cursor": null, "has_more": null});
    let body = json!({"data": null, "error": error, "meta": meta}).to_string();
    Canned::Answer { status: "412 Precondition Failed", headers: String::new(), body }
}

#[tokio::test(flavor = "current_thread")]
async fn a_read_gives_the_version_and_a_write_states_it_back() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let answers = vec![
        Canned::ok(ETAG_V1, envelope(&json!(acme()))),
        Canned::ok(ETAG_V2, envelope(&json!(acme()))),
        Canned::Answer { status: "204 No Content", headers: String::new(), body: String::new() },
    ];
    let server = serve(listener, answers);
    let read = client.read_versioned("companies", RecordRef::Name("Acme")).await.unwrap();
    assert_eq!(read.version, Some(version("1765612345678901")));
    let target = RecordRef::Name("Acme").expecting(read.version.as_ref());
    let written = client.update("companies", target, &acme()).await.unwrap();
    assert_eq!(written.version, Some(version("1765612345678902")));
    let target = RecordRef::id_or_name(Some(7), "Acme").expecting(written.version.as_ref());
    let deleted = client.delete("companies", target).await.unwrap();
    assert_eq!(deleted.version, None);
    let sent = server.join().unwrap();
    assert!(!sent[0].head.contains("if-match"), "{sent:?}");
    assert!(sent[1].head.starts_with("patch /api/v1/companies/acme "), "{sent:?}");
    assert!(sent[1].head.contains("if-match: \"1765612345678901\"\r\n"), "{sent:?}");
    assert!(sent[2].head.starts_with("delete /api/v1/companies/by-id/7 "), "{sent:?}");
    assert!(sent[2].head.contains("if-match: \"1765612345678902\"\r\n"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_without_a_version_sends_no_if_match_and_a_missing_etag_is_no_version() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let answers = vec![
        Canned::ok("", envelope(&json!(acme()))),
        Canned::ok("etag: W/\"7\"\r\n", envelope(&json!(acme()))),
    ];
    let server = serve(listener, answers);
    let written = client.replace("companies", RecordRef::Id(7), &acme()).await.unwrap();
    assert_eq!(written.version, None);
    // A weak tag is no version: nothing a write could state back.
    let read = client.read_single_versioned("tenant-settings").await.unwrap();
    assert_eq!(read.version, None);
    let sent = server.join().unwrap();
    assert!(!sent[0].head.contains("if-match"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_stale_version_is_refused_with_its_code_and_the_writes_key() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let server = serve(listener, vec![stale(), stale()]);
    let expected = version("1765612345678901");
    let body = acme();
    let single = client.replace_single_expecting("tenant-settings", Some(&expected), &body);
    let refused = single.await.unwrap_err();
    assert_eq!(
        (refused.status(), refused.code()),
        (Some(412), Some(ErrorCode::PreconditionFailed))
    );
    assert!(refused.idempotency_key().is_some());
    assert!(!refused.outcome_unknown());
    let target = RecordRef::Name("Acme").expecting(Some(&expected));
    let typed = client.records::<Company>().replace(target, &Company(acme())).await;
    assert_eq!(typed.unwrap_err().code(), Some(ErrorCode::PreconditionFailed));
    let sent = server.join().unwrap();
    assert!(sent[0].head.starts_with("put /api/v1/tenant-settings "), "{sent:?}");
    assert!(sent[0].head.contains("if-match: \"1765612345678901\"\r\n"), "{sent:?}");
    assert!(sent[1].head.contains("if-match: \"1765612345678901\"\r\n"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_whose_answer_was_lost_is_unknown_and_keeps_its_key() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let server = serve(listener, vec![Canned::Lost]);
    let lost = client.create("companies", &acme()).await.unwrap_err();
    assert!(matches!(lost, ClientError::Transport { .. }), "{lost:?}");
    assert!(lost.outcome_unknown());
    let key = lost.idempotency_key().unwrap();
    let sent = server.join().unwrap();
    let header = format!("idempotency-key: {}\r\n", key.as_str());
    assert!(sent[0].head.contains(&header), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_that_reached_no_server_is_known_undone() {
    // Nothing listens on that port: the connection is refused, nothing is sent.
    let client = Client::new(&closed_base())
        .unwrap()
        .with_retry_policy(crate::RetryPolicy::NONE)
        .with_api_key("acme", "key-1");
    let refused = client.create("companies", &acme()).await.unwrap_err();
    assert!(matches!(refused, ClientError::Transport { .. }), "{refused:?}");
    assert!(!refused.outcome_unknown());
    assert!(refused.idempotency_key().is_some());
}

/// One retry, after a short wait (the test's server closes its port before its last answer,
/// so nothing depends on the wait's length).
const ONE_RETRY: crate::RetryPolicy = crate::RetryPolicy {
    max_retries: 1,
    base_delay: Duration::from_millis(10),
    max_delay: Duration::from_millis(10),
    max_retry_after: Duration::from_secs(1),
    max_elapsed: Duration::from_secs(60),
};

#[tokio::test(flavor = "current_thread")]
async fn a_write_whose_retry_found_no_server_after_a_503_is_still_unknown() {
    let (listener, client) = listener_and_client();
    let client = client.with_retry_policy(ONE_RETRY).with_api_key("acme", "key-1");
    let unavailable = Canned::Answer {
        status: "503 Service Unavailable",
        headers: String::new(),
        body: String::new(),
    };
    // The server closes its port, then answers the first try `503`: the retry is refused.
    let server = serve(listener, vec![unavailable]);
    let error = client.create("companies", &acme()).await.unwrap_err();
    let sent = server.join().unwrap();
    assert_eq!(sent.len(), 1);
    let ClientError::EarlierTryMayHaveApplied { last } = &error else { panic!("{error:?}") };
    assert!(matches!(**last, ClientError::Transport { .. }), "{last:?}");
    assert!(!last.outcome_unknown(), "the last try alone sent nothing");
    assert!(error.outcome_unknown());
    let key = error.idempotency_key().unwrap();
    assert!(sent[0].head.contains(&format!("idempotency-key: {}\r\n", key.as_str())));
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_whose_every_try_found_no_server_is_known_undone() {
    let client = Client::new(&closed_base())
        .unwrap()
        .with_retry_policy(ONE_RETRY)
        .with_api_key("acme", "key-1");
    let refused = client.create("companies", &acme()).await.unwrap_err();
    assert!(matches!(refused, ClientError::Transport { .. }), "{refused:?}");
    assert!(!refused.outcome_unknown());
}

#[tokio::test(flavor = "current_thread")]
async fn a_success_whose_body_was_cut_short_was_applied() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let body = envelope(&json!(acme()));
    let server = serve(listener, vec![Canned::CutShort { status: "201 Created", body }]);
    let error = client.create("companies", &acme()).await.unwrap_err();
    server.join().unwrap();
    let ClientError::BodyUnread { status: 201, source: crate::UnreadCause::Failed(_), .. } = &error
    else {
        panic!("{error:?}");
    };
    assert!(!error.outcome_unknown(), "a 201 means the write was applied");
    assert!(error.idempotency_key().is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn a_server_error_whose_body_was_cut_short_is_unknown() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let body = "{\"data\": null".to_owned();
    let cut = Canned::CutShort { status: "503 Service Unavailable", body };
    let server = serve(listener, vec![cut]);
    let error = client.create("companies", &acme()).await.unwrap_err();
    server.join().unwrap();
    assert!(matches!(error, ClientError::BodyUnread { status: 503, .. }), "{error:?}");
    assert!(error.outcome_unknown());
    assert!(error.idempotency_key().is_some());
}

/// A record type read as a plain JSON object, for the typed layer's calls.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Company(Record);

impl crate::ApiRecord for Company {
    const PATH: &'static str = "companies";
}

/// A record type as a struct with no field for link ids, for the typed layer's link memory.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Branch {
    name: String,
    company: Option<String>,
}

impl crate::ApiRecord for Branch {
    const PATH: &'static str = "branches";
}

/// A branch as the server reads it, linking to company 1, named "Test Co" then.
fn read_branch() -> serde_json::Value {
    json!({"name": "North", "company": "Test Co",
           "_links": {"company": {"id": 1, "name": "Test Co"}}})
}

#[tokio::test(flavor = "current_thread")]
async fn a_typed_write_stating_the_version_read_sends_the_links_ids_back() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let answers = vec![
        Canned::ok(ETAG_V1, envelope(&read_branch())),
        Canned::ok(ETAG_V2, envelope(&read_branch())),
        Canned::ok(ETAG_V2, envelope(&read_branch())),
    ];
    let server = serve(listener, answers);
    let branches = client.records::<Branch>();
    let read = branches.read_versioned(RecordRef::Name("North")).await.unwrap();
    let target = RecordRef::Name("North").expecting(read.version.as_ref());
    branches.replace(target, &read.data).await.unwrap();
    // No version stated: names only, as before.
    branches.replace(RecordRef::Name("North"), &read.data).await.unwrap();
    let sent = server.join().unwrap();
    let with_version: serde_json::Value = serde_json::from_str(&sent[1].body).unwrap();
    assert_eq!(with_version["_links"], json!({"company": {"id": 1, "name": "Test Co"}}));
    let without: serde_json::Value = serde_json::from_str(&sent[2].body).unwrap();
    assert_eq!(without.get("_links"), None);
}

/// A job's line as a struct with no field for link ids.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Line {
    company: String,
}

/// A record type with rows, for the typed layer's link memory across an exchange of names.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Job {
    name: String,
    lines: Vec<Line>,
}

impl crate::ApiRecord for Job {
    const PATH: &'static str = "jobs";
}

/// A job as the server reads it, its lines linking to companies 1 and 2 under `names`.
fn read_job(names: [&str; 2]) -> serde_json::Value {
    let [first, second] = names;
    json!({"name": "Brackets", "lines": [
        {"company": first, "_links": {"company": {"id": 1, "name": first}}},
        {"company": second, "_links": {"company": {"id": 2, "name": second}}}
    ]})
}

#[tokio::test(flavor = "current_thread")]
async fn a_typed_write_after_reads_that_disagree_on_a_links_id_is_refused_unsent() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    // Companies 1 and 2 exchanged names between the reads; the job's version did not move.
    let answers = vec![
        Canned::ok(ETAG_V1, envelope(&read_job(["A", "B"]))),
        Canned::ok(ETAG_V1, envelope(&read_job(["B", "A"]))),
    ];
    let server = serve(listener, answers);
    let jobs = client.records::<Job>();
    let first = jobs.read_versioned(RecordRef::Name("Brackets")).await.unwrap();
    jobs.read_versioned(RecordRef::Name("Brackets")).await.unwrap();
    let target = RecordRef::Name("Brackets").expecting(first.version.as_ref());
    let refused = jobs.replace(target, &first.data).await.unwrap_err();
    let ClientError::AmbiguousLink { field } = &refused else { panic!("{refused:?}") };
    assert_eq!(field, "lines[0].company");
    assert!(!refused.outcome_unknown());
    assert_eq!(refused.idempotency_key(), None);
    // Only the two reads reached the server.
    assert_eq!(server.join().unwrap().len(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn a_typed_write_after_reads_that_agree_sends_the_links_ids() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let answers = vec![
        Canned::ok(ETAG_V1, envelope(&read_job(["A", "B"]))),
        Canned::ok(ETAG_V1, envelope(&read_job(["A", "B"]))),
        Canned::ok(ETAG_V2, envelope(&read_job(["A", "B"]))),
    ];
    let server = serve(listener, answers);
    let jobs = client.records::<Job>();
    let first = jobs.read_versioned(RecordRef::Name("Brackets")).await.unwrap();
    jobs.read_versioned(RecordRef::Name("Brackets")).await.unwrap();
    let target = RecordRef::Name("Brackets").expecting(first.version.as_ref());
    jobs.replace(target, &first.data).await.unwrap();
    let sent = server.join().unwrap();
    let written: serde_json::Value = serde_json::from_str(&sent[2].body).unwrap();
    assert_eq!(written["lines"][0]["_links"], json!({"company": {"id": 1, "name": "A"}}));
    assert_eq!(written["lines"][1]["_links"], json!({"company": {"id": 2, "name": "B"}}));
}
