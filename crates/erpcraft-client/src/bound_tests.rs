// SPDX-License-Identifier: AGPL-3.0-only
//! The bound client's tests, against a server on this machine: it signs with its session's
//! credentials, follows a refresh of that session, and once a sign-in or sign-out replaced the
//! session fails with `SessionChanged` and sends nothing (nor refreshes, nor spends, the
//! successor's tokens); its attachment calls, a kept key's upload and delete among them, the
//! same.

use serde_json::json;

use super::*;
use crate::credentials::tests::session;
use crate::credentials::{AfterWait, Credentials};
use crate::loopback::{Canned, closed_base, envelope, listener_and_client, serve};

fn sign_in(client: &Client, suffix: &str) {
    let credentials = Credentials::Session { tenant: "acme".to_owned(), session: session(suffix) };
    client.session_state().with(|store| store.set(credentials));
}

/// The refresh token the client holds now.
fn held_refresh_token(client: &Client) -> Option<String> {
    client
        .session_state()
        .with(|store| store.credentials().session().map(|held| held.refresh_token.clone()))
}

#[test]
fn a_client_without_credentials_cannot_be_bound() {
    let client = Client::new(&closed_base()).unwrap();
    assert!(matches!(client.bound(), Err(ClientError::NotSignedIn)));
}

#[tokio::test(flavor = "current_thread")]
async fn a_bound_client_signs_with_its_session_and_follows_its_refresh() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    let company = json!({"name": "Acme"});
    let answers = vec![
        Canned::ok("", envelope(&company)),
        Canned::ok("", envelope(&json!(session("2")))),
        Canned::ok("", envelope(&company)),
    ];
    let server = serve(listener, answers);
    bound.read("companies", RecordRef::Name("Acme")).await.unwrap();
    bound.refresh().await.unwrap();
    // The refresh rotated the same session: the binding holds, with the new access token.
    assert!(bound.is_current());
    bound.read("companies", RecordRef::Name("Acme")).await.unwrap();
    let sent = server.join().unwrap();
    let heads: Vec<&str> = sent.iter().map(|request| request.head.as_str()).collect();
    assert!(heads[0].contains("authorization: bearer secret-access-1\r\n"), "{heads:?}");
    assert!(sent[1].body.contains("secret-refresh-1"), "{sent:?}");
    assert!(heads[2].contains("authorization: bearer secret-access-2\r\n"), "{heads:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn after_a_new_sign_in_a_bound_client_sends_nothing() {
    // Nothing listens on that port: a call that sent anything would fail as a transport error,
    // not as `SessionChanged`.
    let client = Client::new(&closed_base()).unwrap();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    // A clone signs in as someone else.
    sign_in(&client.clone(), "successor");
    assert!(!bound.is_current());
    let read = bound.read("companies", RecordRef::Id(7)).await;
    assert!(matches!(read, Err(ClientError::SessionChanged)), "{read:?}");
    let body = Record::new();
    let written = bound.update("companies", RecordRef::Name("Acme"), &body).await;
    assert!(matches!(written, Err(ClientError::SessionChanged)), "{written:?}");
    let deleted = bound.delete("companies", RecordRef::Id(7)).await;
    assert!(matches!(deleted, Err(ClientError::SessionChanged)), "{deleted:?}");
    let described = bound.record_types().await;
    assert!(matches!(described, Err(ClientError::SessionChanged)), "{described:?}");
    let typed = bound.records::<Untyped>().read_single().await;
    assert!(matches!(typed, Err(ClientError::SessionChanged)), "{typed:?}");
    // The unbound client signs with the successor, as before.
    assert!(client.is_signed_in());
}

#[tokio::test(flavor = "current_thread")]
async fn after_a_new_sign_in_a_bound_clients_attachment_calls_send_nothing() {
    // Nothing listens on that port: a call that sent anything would fail as a transport error,
    // not as `SessionChanged`.
    let client = Client::new(&closed_base()).unwrap();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    // The key a first try gave back, kept to send the upload and the delete again.
    let kept = bound.with_idempotency_key(IdempotencyKey::parse("upload-1").unwrap());
    sign_in(&client.clone(), "successor");
    let upload = FileUpload::new("notes.txt", b"line one\n".to_vec());
    let attached = kept.attach_file("companies", RecordRef::Name("Acme"), upload).await;
    assert!(matches!(attached, Err(ClientError::SessionChanged)), "{attached:?}");
    let deleted = kept.delete_file(5).await;
    assert!(matches!(deleted, Err(ClientError::SessionChanged)), "{deleted:?}");
    let listed = bound.list_attachments("companies", RecordRef::Id(7)).await;
    assert!(matches!(listed, Err(ClientError::SessionChanged)), "{listed:?}");
    let read = bound.read_file(5).await;
    assert!(matches!(read, Err(ClientError::SessionChanged)), "{read:?}");
    let downloaded = bound.download_file(5, crate::DEFAULT_MAX_DOWNLOAD).await;
    assert!(matches!(downloaded, Err(ClientError::SessionChanged)), "{downloaded:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_bound_upload_signs_with_its_session_and_sends_its_kept_key() {
    let (listener, client) = listener_and_client();
    sign_in(&client, "1");
    let kept = client.bound().unwrap().with_idempotency_key(IdempotencyKey::parse("k-7").unwrap());
    let file = json!({
        "id": 5, "name": "0b9c", "file_name": "notes.txt", "size": 9,
        "content_type": "text/plain", "sha256": "ab".repeat(32), "is_private": true,
        "record_type": "company", "record_id": 7
    });
    let created =
        Canned::Answer { status: "201 Created", headers: String::new(), body: envelope(&file) };
    let server = serve(listener, vec![created]);
    let upload = FileUpload::new("notes.txt", b"line one\n".to_vec());
    let written = kept.attach_file("companies", RecordRef::Id(7), upload).await.unwrap();
    assert_eq!(written.data.id, 5);
    let sent = server.join().unwrap();
    assert!(sent[0].head.contains("authorization: bearer secret-access-1\r\n"), "{sent:?}");
    assert!(sent[0].head.contains("idempotency-key: k-7\r\n"), "{sent:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn after_a_sign_out_a_bound_client_neither_signs_nor_refreshes() {
    let client = Client::new(&closed_base()).unwrap();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    client.session_state().with(crate::credentials::Store::take);
    let read = bound.read_single("tenant-settings").await;
    assert!(matches!(read, Err(ClientError::SessionChanged)), "{read:?}");
    let refreshed = bound.refresh().await;
    assert!(matches!(refreshed, Err(ClientError::SessionChanged)), "{refreshed:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_bound_refresh_never_presents_nor_spends_a_successors_token() {
    let client = Client::new(&closed_base()).unwrap();
    sign_in(&client, "1");
    let bound = client.bound().unwrap();
    sign_in(&client, "successor");
    let refreshed = bound.refresh().await;
    assert!(matches!(refreshed, Err(ClientError::SessionChanged)), "{refreshed:?}");
    assert!(!refreshed.unwrap_err().refresh_token_spent());
    assert_eq!(held_refresh_token(&client).as_deref(), Some("secret-refresh-successor"));
    let ticket = client.session_state().with(|store| store.refresh_ticket()).unwrap();
    let after_wait = client.session_state().with(|store| store.after_wait(&ticket));
    assert!(matches!(after_wait, AfterWait::Proceed), "{after_wait:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_client_bound_to_an_api_key_ends_when_a_session_replaces_it() {
    let (listener, client) = listener_and_client();
    let client = client.with_api_key("acme", "key-1");
    let bound = client.bound().unwrap();
    let server = serve(listener, vec![Canned::ok("", envelope(&json!([])))]);
    bound.record_types().await.unwrap();
    let sent = server.join().unwrap();
    assert!(sent[0].head.contains("authorization: bearer key-1\r\n"), "{sent:?}");
    sign_in(&client, "1");
    let listed = bound.list("companies", &ListQuery::default()).await;
    assert!(matches!(listed, Err(ClientError::SessionChanged)), "{listed:?}");
}

/// A record type read as a plain JSON object, for the typed layer's bound calls.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Untyped(Record);

impl ApiRecord for Untyped {
    const PATH: &'static str = "tenant-settings";
}
