// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed behind a long transaction (#50), against a real Postgres, over a real socket
//! (the app served on `127.0.0.1:0`, as in `changes_api.rs`). An older transaction A takes its
//! transaction id and stays open; a later transaction B writes an audit row and commits. B's
//! change is not delivered while A is open; once A ends (committed, with or without a change of
//! its own, or rolled back) every change comes exactly once, in position order, and the next
//! change after them comes next. A read that holds only a snapshot holds nothing back. Built only
//! with `--features postgres-tests`.
//!
//! Why, as `src/changes/source.rs` reads: a row is released only when its `txid` is below
//! `pg_snapshot_xmin(pg_current_snapshot())`, the oldest transaction id still running anywhere in
//! the cluster. A transaction has an id once it writes, or asks for one (`pg_current_xact_id()`);
//! a read-only transaction never has one, so however long it holds its snapshot it never lowers
//! that bound (it holds back vacuum's horizon, which the feed does not read).
//!
//! Waits are on the socket with a time limit ([`WAIT`]), never a fixed sleep. "Not delivered while
//! A is open" is a wait of [`HELD_FOR`] that must end with nothing. Each test prints how long the
//! held-back change took to arrive after A ended (or after B committed, for the snapshot), seen
//! with `--nocapture`; the server README's "Change feed" section quotes the figure. The bound is
//! cluster-wide, so a test running alongside (another test's open A, a migration) can lengthen a
//! printed delay, never shorten it, and never change what is delivered: take the figures from a
//! run with `--test-threads=1`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]
#![allow(clippy::print_stdout, reason = "the tests print the measured delay for --nocapture")]

mod common;

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use erpcraft_api::{CHANGES_PATH, ClientMessage, FeedCursor, ServerMessage, Target};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use sqlx::PgExecutor;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use common::{COMPANY, Fixture, OTHER_COMPANY, TENANT, TENANT_NAME, User, serve};

const SYSTEM_MANAGER: &str = "System Manager";

/// The one subscription each test makes, to every company.
const SUBSCRIPTION: u32 = 1;

/// The longest any one message may take to arrive.
const WAIT: Duration = Duration::from_secs(15);

/// How long a held-back change must stay undelivered while the older transaction is open: the
/// read the later commit's notification wakes the reader for, and four of its reads every 250 ms
/// while rows are held back (`FeedConfig::held_back_poll`).
const HELD_FOR: Duration = Duration::from_secs(1);

/// A change written as an audit row: the company and the field it names.
type Change = (i64, &'static str);

/// The older transaction A's own change, when it writes one.
const OLDER: Change = (OTHER_COMPANY, "abbr");

/// The later transaction B's change, which commits while A is open.
const LATER: Change = (COMPANY, "tax_id");

/// A change written after A has ended and B's change has come.
const AFTER: Change = (COMPANY, "abbr");

/// A delivered event: its position (`txid`, `id`, from the cursor) and its change.
type Delivered = ((i64, i64), (i64, String));

/// How the older transaction ends.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// It writes a change of its own after B has committed, then commits.
    CommitsItsOwnChange,
    /// It writes no audit row, then commits: no notification comes from its commit.
    CommitsHavingWrittenNoChange,
    /// It writes a change of its own after B has committed, then rolls back.
    RollsBackItsOwnChange,
}

impl Ending {
    fn writes(self) -> bool {
        !matches!(self, Self::CommitsHavingWrittenNoChange)
    }

    fn commits(self) -> bool {
        !matches!(self, Self::RollsBackItsOwnChange)
    }

    /// The changes delivered once A has ended, then the one written after, in order.
    fn delivered(self) -> Vec<Change> {
        match self {
            Self::CommitsItsOwnChange => vec![OLDER, LATER, AFTER],
            Self::CommitsHavingWrittenNoChange | Self::RollsBackItsOwnChange => vec![LATER, AFTER],
        }
    }
}

/// One client connection to the feed, signed in and subscribed to every company.
struct Feed {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl Feed {
    async fn open(address: SocketAddr, user: &User) -> Self {
        let url = format!("ws://{address}{CHANGES_PATH}");
        let (socket, response) = tokio_tungstenite::connect_async(url).await.expect("connect");
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        let mut feed = Self { socket };
        let token = user.api_key.clone();
        feed.send(&ClientMessage::Auth { tenant: TENANT_NAME.to_owned(), token }).await;
        assert_eq!(feed.message().await, ServerMessage::Ready);
        let target = Target::RecordType { path: "companies".to_owned() };
        feed.send(&ClientMessage::Subscribe { id: SUBSCRIPTION, target, after: None }).await;
        match feed.message().await {
            ServerMessage::Subscribed { id: SUBSCRIPTION, .. } => feed,
            other => panic!("expected subscribed, got {other:?}"),
        }
    }

    async fn send(&mut self, message: &ClientMessage) {
        let text = serde_json::to_string(message).expect("write the message");
        self.socket.send(Message::text(text)).await.expect("send");
    }

    /// The next message from the server within [`WAIT`].
    async fn message(&mut self) -> ServerMessage {
        tokio::time::timeout(WAIT, self.next_message()).await.expect("a message in time")
    }

    /// The next message from the server, skipping pings and pongs, however long it takes.
    async fn next_message(&mut self) -> ServerMessage {
        loop {
            let frame = self.socket.next().await.expect("the connection is open").expect("a frame");
            match frame {
                Message::Text(text) => {
                    return serde_json::from_str(text.as_str()).expect("a server message");
                }
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("expected a message, got {other:?}"),
            }
        }
    }

    /// The next message, which must be an event of the subscription.
    async fn event(&mut self) -> Delivered {
        match self.message().await {
            ServerMessage::Event { subscription: SUBSCRIPTION, cursor, change } => {
                (position(&cursor), (change.record_id, change.fields.join(",")))
            }
            other => panic!("expected an event, got {other:?}"),
        }
    }

    /// Checks that nothing arrives for [`HELD_FOR`].
    async fn assert_quiet(&mut self) {
        if let Ok(message) = tokio::time::timeout(HELD_FOR, self.next_message()).await {
            panic!("delivered while an older transaction is open: {message:?}");
        }
    }

    async fn close(mut self) {
        self.socket.close(None).await.expect("close");
    }
}

/// The `(txid, id)` a cursor `"<txid>.<id>"` names.
fn position(cursor: &FeedCursor) -> (i64, i64) {
    let (txid, id) = cursor.0.split_once('.').expect("a cursor is two numbers");
    (txid.parse().expect("a transaction id"), id.parse().expect("a row id"))
}

/// A fixture, its manager and the manager's feed.
async fn start() -> (Fixture, User, Feed) {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let feed = Feed::open(serve(&fixture).await, &manager).await;
    (fixture, manager, feed)
}

/// Writes `change` as one `change` audit row of its company, by `user`, through `executor`.
async fn write_change<'c>(executor: impl PgExecutor<'c>, (record_id, field): Change, user: &User) {
    let changes = json!({"fields": [{"kind": "value", "field": field, "old": "a", "new": "b"}]});
    sqlx::query(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
         VALUES ($1, 'company', $2, 'change', $3, $4::jsonb)",
    )
    .bind(TENANT)
    .bind(record_id)
    .bind(user.principal.user_id.0)
    .bind(changes.to_string())
    .execute(executor)
    .await
    .expect("write the audit row");
}

/// Checks the delivered events are `expected`, at positions that only grow.
fn assert_delivered(delivered: &[Delivered], expected: &[Change]) {
    let changes: Vec<(i64, &str)> =
        delivered.iter().map(|(_, (record, fields))| (*record, fields.as_str())).collect();
    assert_eq!(changes, expected, "each change once, in order: {delivered:?}");
    let in_order = delivered.windows(2).all(|pair| pair[0].0 < pair[1].0);
    assert!(in_order, "positions grow: {delivered:?}");
}

/// A holds its transaction id open while B commits; nothing comes; A ends as `ending` says;
/// then every change comes once, in order, and the change written after them comes next.
async fn held_back_until_the_older_transaction_ends(ending: Ending) {
    let (fixture, manager, mut feed) = start().await;
    let mut older = fixture.db.pool.begin().await.expect("begin the older transaction");
    sqlx::query("SELECT pg_current_xact_id()").execute(&mut *older).await.expect("take an id");
    write_change(&fixture.db.pool, LATER, &manager).await;
    if ending.writes() {
        write_change(&mut *older, OLDER, &manager).await;
    }
    feed.assert_quiet().await;

    if ending.commits() {
        older.commit().await.expect("commit the older transaction");
    } else {
        older.rollback().await.expect("roll the older transaction back");
    }
    let ended = Instant::now();
    let mut expected = ending.delivered();
    let after = expected.pop().expect("the change written after");
    let mut delivered = Vec::new();
    for _ in &expected {
        delivered.push(feed.event().await);
    }
    let delay = ended.elapsed().as_millis();
    println!("change feed delay ({ending:?}): {delay} ms from the older transaction's end");

    write_change(&fixture.db.pool, after, &manager).await;
    delivered.push(feed.event().await);
    expected.push(after);
    assert_delivered(&delivered, &expected);
    feed.close().await;
    fixture.finish().await;
}

#[tokio::test]
async fn a_later_change_waits_for_an_older_transaction_that_then_commits_its_own() {
    held_back_until_the_older_transaction_ends(Ending::CommitsItsOwnChange).await;
}

#[tokio::test]
async fn a_later_change_waits_for_an_older_transaction_that_commits_having_written_none() {
    held_back_until_the_older_transaction_ends(Ending::CommitsHavingWrittenNoChange).await;
}

#[tokio::test]
async fn a_later_change_waits_for_an_older_transaction_that_rolls_back_and_comes_alone() {
    held_back_until_the_older_transaction_ends(Ending::RollsBackItsOwnChange).await;
}

/// A long report: a `REPEATABLE READ, READ ONLY` transaction that has taken its snapshot and
/// stays open. As `src/changes/source.rs` reads, it does not delay the feed: it has no
/// transaction id (checked here), and the release bound `pg_snapshot_xmin` counts only
/// transactions that have one. B's change comes while the report is still open, and the report
/// still reads the snapshot it took before B.
#[tokio::test]
async fn a_read_that_holds_only_a_snapshot_does_not_hold_the_feed_back() {
    let (fixture, manager, mut feed) = start().await;
    let mut report = fixture.db.pool.begin().await.expect("begin the report");
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *report)
        .await
        .expect("read from one snapshot");
    let count = "SELECT count(*) FROM audit_log";
    let before: i64 =
        sqlx::query_scalar(count).fetch_one(&mut *report).await.expect("take the snapshot");
    let id: Option<String> = sqlx::query_scalar("SELECT pg_current_xact_id_if_assigned()::text")
        .fetch_one(&mut *report)
        .await
        .expect("ask for the report's transaction id");
    assert_eq!(id, None, "a read-only transaction has no transaction id");

    write_change(&fixture.db.pool, LATER, &manager).await;
    let committed = Instant::now();
    let delivered = feed.event().await;
    let delay = committed.elapsed().as_millis();
    println!("change feed delay (snapshot held open): {delay} ms from the later commit");
    assert_delivered(&[delivered], &[LATER]);
    let still: i64 =
        sqlx::query_scalar(count).fetch_one(&mut *report).await.expect("read the snapshot again");
    assert_eq!(still, before, "the report still holds the snapshot it took before the change");
    report.rollback().await.expect("end the report");
    feed.close().await;
    fixture.finish().await;
}
