// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed end to end, against a real Postgres, over a real socket: the app served on
//! `127.0.0.1:0` and a WebSocket client (tokio-tungstenite). Changes are made through the HTTP
//! API, or as audit rows written straight into the table where a test needs control over
//! transactions. Every wait is on the socket, with a time limit; none is a sleep. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use erpcraft_api::{
    CHANGES_PATH, ClientMessage, ErrorCode, FeedCursor, Operation, ServerMessage, Target,
};
use erpcraft_server::{Config, FeedConfig, PoolSettings};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use common::{COMPANY, Fixture, OTHER_COMPANY, TENANT, TENANT_NAME, US, User, serve};

const COMPANIES: &str = "/api/v1/companies";
const SYSTEM_MANAGER: &str = "System Manager";
const ACCOUNTS_USER: &str = "Accounts User";

/// The longest any one message may take to arrive.
const WAIT: Duration = Duration::from_secs(15);

/// Well within the binary's ten-second wait for the feed to close on shutdown.
const PROMPTLY: Duration = Duration::from_secs(5);

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

fn companies() -> Target {
    Target::RecordType { path: "companies".to_owned() }
}

/// One client connection to the feed.
struct Feed {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Feed {
    async fn connect(address: SocketAddr) -> Self {
        let url = format!("ws://{address}{CHANGES_PATH}");
        let (socket, response) = tokio_tungstenite::connect_async(url).await.expect("connect");
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        Self { socket }
    }

    async fn send(&mut self, message: &ClientMessage) {
        let text = serde_json::to_string(message).expect("write the message");
        self.socket.send(Message::text(text)).await.expect("send");
    }

    async fn send_raw(&mut self, frame: Message) {
        self.socket.send(frame).await.expect("send");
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

    /// Waits until the server closes the connection.
    async fn expect_closed(&mut self) {
        loop {
            let frame =
                tokio::time::timeout(WAIT, self.socket.next()).await.expect("closed in time");
            match frame {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(other)) => panic!("expected the close, got {other:?}"),
            }
        }
    }

    /// Signs in as `user` and expects `ready`.
    async fn sign_in(&mut self, user: &User) {
        let auth =
            ClientMessage::Auth { tenant: user.tenant_name.clone(), token: user.api_key.clone() };
        self.send(&auth).await;
        assert_eq!(self.next().await, ServerMessage::Ready);
    }

    /// Subscribes `id` to `target` from `after`, and returns the cursor `subscribed` gave.
    async fn subscribe(
        &mut self,
        id: u32,
        target: Target,
        after: Option<FeedCursor>,
    ) -> FeedCursor {
        self.send(&ClientMessage::Subscribe { id, target, after }).await;
        match self.next().await {
            ServerMessage::Subscribed { id: answered, cursor } if answered == id => cursor,
            other => panic!("expected subscribed {id}, got {other:?}"),
        }
    }

    /// The next message, which must be an event: its subscription, cursor and change.
    async fn event(&mut self) -> (u32, FeedCursor, erpcraft_api::Change) {
        match self.next().await {
            ServerMessage::Event { subscription, cursor, change } => (subscription, cursor, change),
            other => panic!("expected an event, got {other:?}"),
        }
    }

    /// The next message, which must be an error: its subscription and code.
    async fn error(&mut self) -> (Option<u32>, ErrorCode, String) {
        match self.next().await {
            ServerMessage::Error { subscription, error } => {
                (subscription, error.code, error.message)
            }
            other => panic!("expected an error, got {other:?}"),
        }
    }

    async fn close(mut self) {
        self.socket.close(None).await.expect("close");
    }
}

/// Changes company `id`'s fields to `patch` through the API as `user`.
async fn patch_company(fixture: &Fixture, user: &User, (id, patch): (i64, Value), key: &str) {
    let uri = format!("{COMPANIES}/by-id/{id}");
    let reply = fixture.write(user, (Method::PATCH, &uri), (Some(&patch), key)).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
}

/// Writes one `change` audit row of company `record_id` naming `field` on `conn`, as `user`.
async fn audit_change(conn: &mut sqlx::PgConnection, (record_id, field): (i64, &str), user: &User) {
    let changes = json!({"fields": [{"kind": "value", "field": field, "old": "a", "new": "b"}]});
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
         VALUES ($1, 'company', $2, 'change', $3, $4::jsonb)",
    )
    .bind(TENANT)
    .bind(record_id)
    .bind(user.principal.user_id.0)
    .bind(changes.to_string())
    .execute(conn)
    .await
    .expect("write the audit row");
}

/// `change`'s record, operation and fields.
fn what(change: &erpcraft_api::Change) -> (&str, i64, Operation, Vec<&str>) {
    let fields = change.fields.iter().map(String::as_str).collect();
    (change.path.as_str(), change.record_id, change.operation, fields)
}

#[tokio::test]
async fn a_subscriber_sees_a_create_a_change_and_a_delete_made_through_the_api() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    feed.subscribe(1, companies(), None).await;

    let body = company("Acme Ltd", "AL");
    let created = fixture.write(&manager, (Method::POST, COMPANIES), (Some(&body), "c-1")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    let acme = fixture.company_id("Acme Ltd").await.expect("the company was made");
    let (subscription, created_at, change) = feed.event().await;
    assert_eq!(subscription, 1);
    assert_eq!(what(&change), ("companies", acme, Operation::Create, vec![]));
    assert!(change.at.ends_with('Z') && change.at.len() == "2026-01-15T09:30:00Z".len());

    patch_company(&fixture, &manager, (acme, json!({ "abbr": "ACME" })), "c-2").await;
    let (_, changed_at, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", acme, Operation::Change, vec!["abbr"]));

    let uri = format!("{COMPANIES}/by-id/{acme}");
    let deleted = fixture.write(&manager, (Method::DELETE, &uri), (None, "c-3")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{deleted:?}");
    let (_, deleted_at, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", acme, Operation::Delete, vec![]));
    assert!(created_at != changed_at && changed_at != deleted_at);
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_user_who_may_not_read_is_refused_and_one_who_loses_the_right_gets_nothing_more() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    let reader = fixture.user("reader@example.com", &[ACCOUNTS_USER]).await;
    let address = serve(&fixture).await;

    // No role reads companies: the type is forbidden, one record reads as missing, with the
    // read route's own message.
    let mut refused = Feed::connect(address).await;
    refused.sign_in(&nobody).await;
    refused.send(&ClientMessage::Subscribe { id: 1, target: companies(), after: None }).await;
    let (subscription, code, _) = refused.error().await;
    assert_eq!((subscription, code), (Some(1), ErrorCode::Forbidden));
    let one = Target::Record { path: "companies".to_owned(), record_id: COMPANY };
    refused.send(&ClientMessage::Subscribe { id: 2, target: one, after: None }).await;
    let missing =
        fixture.call(&nobody, (Method::GET, "/api/v1/companies/No%20Such%20Co"), None).await;
    let (subscription, code, message) = refused.error().await;
    assert_eq!((subscription, code), (Some(2), ErrorCode::NotFound));
    assert_eq!(Some(message.as_str()), missing.body["error"]["message"].as_str());
    refused.close().await;

    // The reader watches companies, and currencies (which every user reads, through All).
    let mut feed = Feed::connect(address).await;
    feed.sign_in(&reader).await;
    feed.subscribe(1, companies(), None).await;
    feed.subscribe(2, Target::RecordType { path: "currencies".to_owned() }, None).await;
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "T-1" })), "b-1").await;
    let (subscription, _, change) = feed.event().await;
    assert_eq!((subscription, what(&change).2), (1, Operation::Change));

    // The reader loses Accounts User: the next company change is not sent; the currency change
    // written after it is the next thing the reader gets.
    sqlx::query("DELETE FROM user__roles WHERE tenant_id = $1 AND parent = $2")
        .bind(TENANT)
        .bind(reader.principal.user_id.0)
        .execute(&fixture.db.pool)
        .await
        .expect("take the role away");
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "T-2" })), "b-2").await;
    let usd = common::db::usd_row(&fixture.db.pool, TENANT).await;
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
         VALUES ($1, 'currency', $2, 'change', $3, '{\"fields\": []}'::jsonb)",
    )
    .bind(TENANT)
    .bind(usd)
    .bind(manager.principal.user_id.0)
    .execute(&fixture.db.pool)
    .await
    .expect("write the currency's audit row");
    let (subscription, _, change) = feed.event().await;
    assert_eq!((subscription, change.path.as_str(), change.record_id), (2, "currencies", usd));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_reconnect_after_the_last_cursor_gets_exactly_what_it_missed_in_order() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let address = serve(&fixture).await;
    let mut first = Feed::connect(address).await;
    first.sign_in(&manager).await;
    first.subscribe(1, companies(), None).await;
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "A" })), "r-1").await;
    let (_, last_seen, _) = first.event().await;
    first.close().await;

    // Made while no one listens.
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "B" })), "r-2").await;
    patch_company(&fixture, &manager, (OTHER_COMPANY, json!({ "abbr": "OC2" })), "r-3").await;

    let mut second = Feed::connect(address).await;
    second.sign_in(&manager).await;
    let resumed = second.subscribe(7, companies(), Some(last_seen.clone())).await;
    assert_eq!(resumed, last_seen);
    let (subscription, b, change) = second.event().await;
    assert_eq!(subscription, 7);
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    let (_, c, change) = second.event().await;
    assert_eq!(what(&change), ("companies", OTHER_COMPANY, Operation::Change, vec!["abbr"]));
    assert!(b != last_seen && c != b);

    // Then live, with nothing sent twice: the next event is the next change.
    patch_company(&fixture, &manager, (COMPANY, json!({ "abbr": "TC2" })), "r-4").await;
    let (_, _, change) = second.event().await;
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["abbr"]));
    second.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_row_of_an_older_transaction_that_commits_later_is_still_delivered_first() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    feed.subscribe(1, companies(), None).await;

    // The older transaction takes its id first and holds it open.
    let mut older = fixture.db.pool.begin().await.expect("begin the older transaction");
    sqlx::query("SELECT pg_current_xact_id()").execute(&mut *older).await.expect("take an id");
    // A newer one writes its row and commits: its row has the smaller id.
    let mut newer = fixture.db.pool.acquire().await.expect("a second connection");
    audit_change(&mut newer, (COMPANY, "tax_id"), &manager).await;
    // The older one writes its row (the larger id) and commits last.
    audit_change(&mut older, (OTHER_COMPANY, "abbr"), &manager).await;
    older.commit().await.expect("commit the older transaction");

    let (_, first, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", OTHER_COMPANY, Operation::Change, vec!["abbr"]));
    let (_, second, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    assert!(first != second);
    drop(newer);
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn no_auth_in_time_another_first_message_and_a_bad_token_are_refused() {
    let change_feed = FeedConfig { auth_timeout: Duration::from_secs(1), ..FeedConfig::default() };
    let fixture = Fixture::with_config(Config { change_feed, ..Config::default() }).await;
    let address = serve(&fixture).await;

    let mut silent = Feed::connect(address).await;
    assert_eq!(silent.error().await.0, None);
    silent.expect_closed().await;

    let mut eager = Feed::connect(address).await;
    eager.send(&ClientMessage::Subscribe { id: 1, target: companies(), after: None }).await;
    assert_eq!(eager.error().await.1, ErrorCode::Unauthenticated);
    eager.expect_closed().await;

    let mut forged = Feed::connect(address).await;
    let token = format!("kak_{}", "0".repeat(64));
    forged.send(&ClientMessage::Auth { tenant: TENANT_NAME.to_owned(), token }).await;
    let (subscription, code, _) = forged.error().await;
    assert_eq!((subscription, code), (None, ErrorCode::Unauthenticated));
    forged.expect_closed().await;

    let mut binary = Feed::connect(address).await;
    binary.send_raw(Message::binary(vec![1, 2, 3])).await;
    assert_eq!(binary.error().await.1, ErrorCode::BadRequest);
    binary.expect_closed().await;
    fixture.finish().await;
}

#[tokio::test]
async fn another_tenants_changes_are_never_delivered() {
    let fixture = Fixture::new().await;
    common::db::add_other_tenant(&fixture.db).await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    feed.subscribe(1, companies(), None).await;

    // The other tenant's row names the same record type and record id, and commits first.
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, \
                                changes) \
         VALUES ($1, 'company', $2, 'change', 'seeding', '{\"fields\": []}'::jsonb)",
    )
    .bind(common::db::OTHER_TENANT)
    .bind(COMPANY)
    .execute(&fixture.db.pool)
    .await
    .expect("write the other tenant's row");
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "OWN" })), "t-1").await;

    let (_, _, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn each_tenants_changes_reach_its_own_subscribers_live_and_caught_up() {
    let fixture = Fixture::new().await;
    common::db::add_other_tenant(&fixture.db).await;
    let ours = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let other = (common::db::OTHER_TENANT, "Other");
    let theirs = fixture.user_in(other, ("manager@example.com", &[SYSTEM_MANAGER])).await;
    let address = serve(&fixture).await;
    let mut our_feed = Feed::connect(address).await;
    let mut their_feed = Feed::connect(address).await;
    our_feed.sign_in(&ours).await;
    their_feed.sign_in(&theirs).await;
    let our_start = our_feed.subscribe(1, companies(), None).await;
    let their_start = their_feed.subscribe(1, companies(), None).await;

    // The reader reads every tenant's rows; each goes only to its own tenant's subscribers.
    let their_company = company("Their Co", "TH");
    let made =
        fixture.write(&theirs, (Method::POST, COMPANIES), (Some(&their_company), "t-1")).await;
    assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
    patch_company(&fixture, &ours, (COMPANY, json!({ "tax_id": "OURS" })), "o-1").await;
    let (_, _, created) = their_feed.event().await;
    let theirs_id = created.record_id;
    assert_eq!(what(&created), ("companies", theirs_id, Operation::Create, vec![]));
    let (_, _, change) = our_feed.event().await;
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    patch_company(&fixture, &theirs, (theirs_id, json!({ "tax_id": "THEIRS" })), "t-2").await;
    let (_, _, change) = their_feed.event().await;
    assert_eq!(what(&change), ("companies", theirs_id, Operation::Change, vec!["tax_id"]));
    // A catch-up reads its own tenant's rows, in a transaction for that tenant.
    our_feed.subscribe(2, companies(), Some(our_start)).await;
    let (subscription, _, change) = our_feed.event().await;
    assert_eq!((subscription, what(&change).1), (2, COMPANY));
    their_feed.subscribe(2, companies(), Some(their_start)).await;
    let replayed = [their_feed.event().await, their_feed.event().await];
    let operations: Vec<_> =
        replayed.iter().map(|(id, _, change)| (*id, change.operation)).collect();
    assert_eq!(operations, [(2, Operation::Create), (2, Operation::Change)]);
    our_feed.close().await;
    their_feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_revoked_key_is_sent_no_history_and_a_renewed_sign_in_resumes_from_the_cursor() {
    // Every event and subscription rechecks the token.
    let change_feed = FeedConfig { auth_recheck: Duration::ZERO, ..FeedConfig::default() };
    let fixture = Fixture::with_config(Config { change_feed, ..Config::default() }).await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    // A cursor from now, from a subscription the company change does not match (so no live
    // event, and no token check, comes from it).
    let currencies = Target::RecordType { path: "currencies".to_owned() };
    let before = feed.subscribe(1, currencies, None).await;
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "H-1" })), "k-1").await;

    sqlx::query("UPDATE api_keys SET revoked_at = now() WHERE tenant_id = $1 AND user_id = $2")
        .bind(TENANT)
        .bind(manager.principal.user_id.0)
        .execute(&fixture.db.pool)
        .await
        .expect("revoke the key");
    let resume = ClientMessage::Subscribe { id: 2, target: companies(), after: Some(before) };
    feed.send(&resume).await;
    // The lapse, said once for the connection, then the refused subscription: no `subscribed`,
    // no event.
    assert_eq!(feed.error().await.1, ErrorCode::Unauthenticated);
    let (subscription, code, _) = feed.error().await;
    assert_eq!((subscription, code), (Some(2), ErrorCode::Unauthenticated));

    let renewed = fixture
        .auth
        .create_api_key(manager.principal.tenant_id, manager.principal.user_id, "renewed")
        .await
        .expect("make a new key");
    feed.sign_in(&User { api_key: renewed.key.expose().to_owned(), ..manager.clone() }).await;
    feed.send(&resume).await;
    assert!(matches!(feed.next().await, ServerMessage::Subscribed { id: 2, .. }));
    let (subscription, _, change) = feed.event().await;
    assert_eq!(subscription, 2);
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_pool_of_one_connection_still_serves_requests_and_the_feed() {
    let settings = PoolSettings {
        max_connections: NonZeroU32::MIN,
        acquire_timeout: Duration::from_secs(3),
        ..PoolSettings::default()
    };
    let fixture = Fixture::with_pool(Config::default(), settings).await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    feed.subscribe(1, companies(), None).await;
    // The listener holds a connection of its own, not the pool's only one.
    patch_company(&fixture, &manager, (COMPANY, json!({ "tax_id": "ONE" })), "p-1").await;
    let (_, _, change) = feed.event().await;
    assert_eq!(what(&change), ("companies", COMPANY, Operation::Change, vec!["tax_id"]));
    let ready = fixture.send(common::request(None, (Method::GET, "/readyz"), (None, None))).await;
    assert_eq!(ready.status, StatusCode::OK, "{ready:?}");
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn shutdown_closes_a_connection_whose_catch_up_waits_on_the_database() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let mut feed = Feed::connect(serve(&fixture).await).await;
    feed.sign_in(&manager).await;
    let from = feed.subscribe(1, companies(), None).await;

    // The catch-up's first read waits on this lock until the transaction ends.
    let mut lock = fixture.db.pool.begin().await.expect("begin the locking transaction");
    sqlx::query("LOCK TABLE audit_log IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .expect("lock the audit log");
    feed.subscribe(2, companies(), Some(from)).await;
    fixture.state.stop_change_feed();
    tokio::time::timeout(PROMPTLY, feed.expect_closed())
        .await
        .expect("closed while the catch-up still waits");
    drop(feed);
    // Within the statement timeout (20 s), so the query was not left to time out first.
    tokio::time::timeout(WAIT, fixture.state.change_feed_closed())
        .await
        .expect("every connection is closed");
    lock.rollback().await.expect("release the lock");
    fixture.finish().await;
}
