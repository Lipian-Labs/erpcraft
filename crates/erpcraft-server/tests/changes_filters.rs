// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed's list subscriptions and deletes for restricted users (#49), end to end
//! against a real Postgres over a real socket, as `changes_api.rs` runs the rest of the feed. A
//! list is sent the changes of the rows that match its filters, and told with `left` when one
//! stops matching; a user who may not read a record is sent nothing of it; a user restricted by
//! user permissions sees the deletes of the records they could read, and, for a delete row that
//! keeps no link ids, none. That nothing was sent is shown by the next event being a later one.
//! Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use erpcraft_api::{
    CHANGES_PATH, Change, ClientMessage, ErrorCode, FieldFilter, Operation, ServerMessage, Target,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use common::{COMPANY, Fixture, OTHER_COMPANY, TENANT, US, User, serve};

const COMPANIES: &str = "/api/v1/companies";
const SYSTEM_MANAGER: &str = "System Manager";
const ACCOUNTS_USER: &str = "Accounts User";

/// The longest any one message may take to arrive.
const WAIT: Duration = Duration::from_secs(15);

/// One client connection to the feed.
struct Feed {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Feed {
    /// A connection signed in as `user`.
    async fn signed_in(address: SocketAddr, user: &User) -> Self {
        let url = format!("ws://{address}{CHANGES_PATH}");
        let (socket, _) = tokio_tungstenite::connect_async(url).await.expect("connect");
        let mut feed = Self { socket };
        let auth =
            ClientMessage::Auth { tenant: user.tenant_name.clone(), token: user.api_key.clone() };
        feed.send(&auth).await;
        assert_eq!(feed.next().await, ServerMessage::Ready);
        feed
    }

    async fn send(&mut self, message: &ClientMessage) {
        let text = serde_json::to_string(message).expect("write the message");
        self.socket.send(Message::text(text)).await.expect("send");
    }

    /// The next message from the server, skipping pings and pongs.
    async fn next(&mut self) -> ServerMessage {
        loop {
            let frame = tokio::time::timeout(WAIT, self.socket.next())
                .await
                .expect("a message in time")
                .expect("the connection is open")
                .expect("a frame");
            match frame {
                Message::Text(text) => {
                    return serde_json::from_str(text.as_str()).expect("a server message");
                }
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("expected a message, got {other:?}"),
            }
        }
    }

    /// Subscribes `id` to `target` from now, and expects `subscribed`.
    async fn subscribe(&mut self, id: u32, target: Target) {
        self.send(&ClientMessage::Subscribe { id, target, after: None }).await;
        let answer = self.next().await;
        let subscribed = matches!(answer, ServerMessage::Subscribed { id: got, .. } if got == id);
        assert!(subscribed, "{answer:?}");
    }

    /// The next change that is not a create. A subscription with no cursor is sent every row
    /// released from then on, and a row is released only once no older transaction is open, so
    /// the create of a record made just before subscribing can still arrive.
    async fn change_past_creates(&mut self) -> Change {
        loop {
            let change = self.change().await;
            if change.operation != Operation::Create {
                return change;
            }
        }
    }

    /// The next message, which must be an event: its change.
    async fn change(&mut self) -> Change {
        match self.next().await {
            ServerMessage::Event { change, .. } => change,
            other => panic!("expected an event, got {other:?}"),
        }
    }

    async fn close(mut self) {
        self.socket.close(None).await.expect("close");
    }
}

/// `change`'s record, operation, fields and `left`.
fn what(change: &Change) -> (i64, Operation, Vec<&str>, bool) {
    let fields = change.fields.iter().map(String::as_str).collect();
    (change.record_id, change.operation, fields, change.left)
}

/// The companies whose tax id is `OPEN`.
fn open_companies() -> Target {
    Target::List { path: "companies".to_owned(), filters: vec![FieldFilter::eq("tax_id", "OPEN")] }
}

/// Changes company `id`'s fields to `patch` as `user`.
async fn patch(fixture: &Fixture, user: &User, (id, patch): (i64, Value), key: &str) {
    let uri = format!("{COMPANIES}/by-id/{id}");
    let reply = fixture.write(user, (Method::PATCH, &uri), (Some(&patch), key)).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
}

/// Creates a company named `name` with `abbr` and `tax_id` as `user`, and returns its id.
async fn create(fixture: &Fixture, user: &User, (name, abbr, tax_id): (&str, &str, &str)) -> i64 {
    let body = json!({
        "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD",
        "tax_id": tax_id
    });
    let key = format!("create-{abbr}");
    let reply = fixture.write(user, (Method::POST, COMPANIES), (Some(&body), &key)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{reply:?}");
    fixture.company_id(name).await.expect("the company was made")
}

/// Deletes company `id` as `user`.
async fn delete(fixture: &Fixture, user: &User, id: i64) {
    let uri = format!("{COMPANIES}/by-id/{id}");
    let key = format!("delete-{id}");
    let reply = fixture.write(user, (Method::DELETE, &uri), (None, &key)).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{reply:?}");
}

#[tokio::test]
async fn a_list_is_sent_the_rows_that_match_and_told_when_one_leaves() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::signed_in(serve(&fixture).await, &manager).await;
    feed.subscribe(1, open_companies()).await;

    patch(&fixture, &manager, (COMPANY, json!({ "tax_id": "OPEN" })), "l-1").await;
    assert_eq!(what(&feed.change().await), (COMPANY, Operation::Change, vec!["tax_id"], false));
    // Outside the list, and no filtered field changed: nothing.
    patch(&fixture, &manager, (OTHER_COMPANY, json!({ "abbr": "OC2" })), "l-2").await;
    patch(&fixture, &manager, (COMPANY, json!({ "abbr": "TC2" })), "l-3").await;
    assert_eq!(what(&feed.change().await), (COMPANY, Operation::Change, vec!["abbr"], false));
    // Leaves the list, then another row enters it.
    patch(&fixture, &manager, (COMPANY, json!({ "tax_id": "CLOSED" })), "l-4").await;
    assert_eq!(what(&feed.change().await), (COMPANY, Operation::Change, vec!["tax_id"], true));
    patch(&fixture, &manager, (OTHER_COMPANY, json!({ "tax_id": "OPEN" })), "l-5").await;
    let change = feed.change().await;
    let entered = what(&change);
    assert_eq!(entered, (OTHER_COMPANY, Operation::Change, vec!["tax_id"], false));

    // A delete is matched against the values its audit row kept.
    let acme = create(&fixture, &manager, ("Acme Ltd", "AL", "OPEN")).await;
    assert_eq!(what(&feed.change().await), (acme, Operation::Create, vec![], false));
    let beta = create(&fixture, &manager, ("Beta Ltd", "BL", "NONE")).await;
    delete(&fixture, &manager, beta).await;
    delete(&fixture, &manager, acme).await;
    assert_eq!(what(&feed.change().await), (acme, Operation::Delete, vec![], false));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_list_user_who_may_not_read_a_record_is_sent_nothing_of_it() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let reader = fixture.user("reader@example.com", &[ACCOUNTS_USER]).await;
    fixture.restrict_to_company(&reader, OTHER_COMPANY).await;
    let address = serve(&fixture).await;
    let mut feed = Feed::signed_in(address, &reader).await;

    // Refused before anything is read: a field companies lack, a list of a single record type.
    let unknown = vec![FieldFilter::eq("no_such_field", "x")];
    let bad = Target::List { path: "companies".to_owned(), filters: unknown };
    let settings = Target::List { path: "tenant-settings".to_owned(), filters: Vec::new() };
    for (id, target) in [(1, bad), (2, settings)] {
        feed.send(&ClientMessage::Subscribe { id, target, after: None }).await;
        let answer = feed.next().await;
        let ServerMessage::Error { subscription, error } = answer else { panic!("{answer:?}") };
        assert_eq!((subscription, error.code), (Some(id), ErrorCode::BadRequest));
    }

    feed.subscribe(3, open_companies()).await;
    patch(&fixture, &manager, (COMPANY, json!({ "tax_id": "OPEN" })), "r-1").await;
    patch(&fixture, &manager, (OTHER_COMPANY, json!({ "tax_id": "OPEN" })), "r-2").await;
    let change = feed.change().await;
    let seen = what(&change);
    assert_eq!(seen, (OTHER_COMPANY, Operation::Change, vec!["tax_id"], false));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_restricted_user_sees_the_deletes_of_the_records_they_could_read_and_no_other() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let held = fixture.user("held@example.com", &[ACCOUNTS_USER]).await;
    let acme = create(&fixture, &manager, ("Acme Ltd", "AL", "A")).await;
    let beta = create(&fixture, &manager, ("Beta Ltd", "BL", "B")).await;
    fixture.restrict_to_company(&held, COMPANY).await;
    fixture.restrict_to_company(&held, acme).await;
    let mut feed = Feed::signed_in(serve(&fixture).await, &held).await;
    feed.subscribe(1, Target::RecordType { path: "companies".to_owned() }).await;

    delete(&fixture, &manager, beta).await;
    patch(&fixture, &manager, (COMPANY, json!({ "tax_id": "SEEN" })), "d-1").await;
    let change = feed.change_past_creates().await;
    assert_eq!(what(&change), (COMPANY, Operation::Change, vec!["tax_id"], false));
    delete(&fixture, &manager, acme).await;
    let change = feed.change_past_creates().await;
    assert_eq!(what(&change), (acme, Operation::Delete, vec![], false));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_delete_row_without_link_ids_still_reaches_only_unrestricted_users() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let held = fixture.user("held@example.com", &[ACCOUNTS_USER]).await;
    fixture.restrict_to_company(&held, COMPANY).await;
    let address = serve(&fixture).await;
    let mut held_feed = Feed::signed_in(address, &held).await;
    let mut manager_feed = Feed::signed_in(address, &manager).await;
    let companies = Target::RecordType { path: "companies".to_owned() };
    held_feed.subscribe(1, companies.clone()).await;
    manager_feed.subscribe(1, companies).await;

    // A delete row as one written before the link ids were kept.
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
         VALUES ($1, 'company', $2, 'delete', $3, '{\"fields\": []}'::jsonb)",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(manager.principal.user_id.0)
    .execute(&fixture.db.pool)
    .await
    .expect("write the delete row");
    patch(&fixture, &manager, (COMPANY, json!({ "tax_id": "AFTER" })), "n-1").await;
    assert_eq!(what(&manager_feed.change().await), (COMPANY, Operation::Delete, vec![], false));
    let change = held_feed.change().await;
    let seen = what(&change);
    assert_eq!(seen, (COMPANY, Operation::Change, vec!["tax_id"], false));
    held_feed.close().await;
    manager_feed.close().await;
    fixture.finish().await;
}
