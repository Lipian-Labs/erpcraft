// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-client` against the real server, over a real socket and a real Postgres: sign-in,
//! record calls and the change feed together, as a program would use them. The server's own
//! tests speak the protocol by hand (`changes_api.rs`); these check that the client and the
//! server agree. Every wait is on the feed, with a time limit; none is a sleep. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::time::Duration;

use erpcraft_api::{ErrorCode, SignInRequest};
use erpcraft_client::{
    Change, Client, ClientError, FeedEvent, Operation, Record, RecordRef, Subscription,
};
use serde_json::json;

use common::{Fixture, PASSWORD, TENANT_NAME, US, User, serve};

const COMPANIES: &str = "companies";
const SYSTEM_MANAGER: &str = "System Manager";

/// The longest any one event may take to arrive.
const WAIT: Duration = Duration::from_secs(15);

fn company(name: &str, abbr: &str) -> Record {
    let body =
        json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" });
    body.as_object().cloned().expect("a JSON object")
}

fn abbr(value: &str) -> Record {
    json!({ "abbr": value }).as_object().cloned().expect("a JSON object")
}

/// A client for the app `fixture` serves, not signed in.
async fn client_of(fixture: &Fixture) -> Client {
    let address = serve(fixture).await;
    Client::new(&format!("http://{address}")).expect("a loopback address is accepted")
}

async fn sign_in(client: &Client, user: &User) {
    let request = SignInRequest {
        tenant: TENANT_NAME.to_owned(),
        email: user.email.clone(),
        password: PASSWORD.to_owned(),
        code: None,
    };
    client.sign_in(request).await.expect("sign in");
}

/// The next change `subscription` yields, within [`WAIT`].
async fn next_change(subscription: &mut Subscription) -> Change {
    let item = tokio::time::timeout(WAIT, subscription.next()).await.expect("an event in time");
    match item.expect("the subscription is open").expect("no error") {
        FeedEvent::Changed(change) => change,
        other => panic!("expected a change, got {other:?}"),
    }
}

/// `change`'s record, operation and fields.
fn what(change: &Change) -> (&str, i64, Operation, Vec<&str>) {
    let fields = change.fields.iter().map(String::as_str).collect();
    (change.path.as_str(), change.record_id, change.operation, fields)
}

#[tokio::test]
async fn a_signed_in_client_sees_its_writes_on_the_feed_and_reads_them_back() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let client = client_of(&fixture).await;
    sign_in(&client, &manager).await;

    let (feed, driver) = client.changes().expect("signed in");
    let running = tokio::spawn(driver.run());
    let mut companies = feed.subscribe_record_type(COMPANIES).expect("a valid path");
    tokio::time::timeout(WAIT, companies.live()).await.expect("live in time").expect("accepted");

    let created = client.create(COMPANIES, &company("Acme Ltd", "AL")).await.expect("create");
    assert!(!created.replayed);
    let acme = fixture.company_id("Acme Ltd").await.expect("the company was made");
    assert_eq!(created.data.get("id"), Some(&json!(acme)));
    let change = next_change(&mut companies).await;
    assert_eq!(what(&change), (COMPANIES, acme, Operation::Create, vec![]));

    client.update(COMPANIES, RecordRef::Id(acme), &abbr("ACME")).await.expect("update");
    let change = next_change(&mut companies).await;
    assert_eq!(what(&change), (COMPANIES, acme, Operation::Change, vec!["abbr"]));
    let read = client.read(COMPANIES, RecordRef::Id(change.record_id)).await.expect("read");
    assert_eq!(read.get("abbr"), Some(&json!("ACME")));

    client.delete(COMPANIES, RecordRef::Id(acme)).await.expect("delete");
    let change = next_change(&mut companies).await;
    assert_eq!(what(&change), (COMPANIES, acme, Operation::Delete, vec![]));

    drop(companies);
    drop(feed);
    let stopped = tokio::time::timeout(WAIT, running).await.expect("the driver stops in time");
    stopped.expect("the driver did not panic").expect("a dropped feed is not an error");
    client.sign_out().await.expect("sign out");
    fixture.finish().await;
}

#[tokio::test]
async fn a_record_subscription_gets_only_its_record() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let client = client_of(&fixture).await.with_api_key(TENANT_NAME, &manager.api_key);
    client.create(COMPANIES, &company("Acme Ltd", "AL")).await.expect("create");
    client.create(COMPANIES, &company("Bolt Ltd", "BL")).await.expect("create");
    let acme = fixture.company_id("Acme Ltd").await.expect("the company was made");
    let bolt = fixture.company_id("Bolt Ltd").await.expect("the company was made");

    let (feed, driver) = client.changes().expect("an API key signs the feed too");
    let running = tokio::spawn(driver.run());
    let mut only_bolt = feed.subscribe_record(COMPANIES, bolt).expect("a valid path");
    tokio::time::timeout(WAIT, only_bolt.live()).await.expect("live in time").expect("accepted");

    // Acme changes first. A subscription "from now" may still be sent a change committed just
    // before it began (Bolt's create), never another record's: every event is Bolt's, and the
    // change arrives.
    client.update(COMPANIES, RecordRef::Id(acme), &abbr("ACME")).await.expect("update");
    client.update(COMPANIES, RecordRef::Id(bolt), &abbr("BOLT")).await.expect("update");
    let mut change = next_change(&mut only_bolt).await;
    if change.operation == Operation::Create {
        assert_eq!(what(&change), (COMPANIES, bolt, Operation::Create, vec![]));
        change = next_change(&mut only_bolt).await;
    }
    assert_eq!(what(&change), (COMPANIES, bolt, Operation::Change, vec!["abbr"]));

    drop(only_bolt);
    drop(feed);
    let stopped = tokio::time::timeout(WAIT, running).await.expect("the driver stops in time");
    stopped.expect("the driver did not panic").expect("a dropped feed is not an error");
    fixture.finish().await;
}

#[tokio::test]
async fn a_client_that_may_not_read_is_refused_when_it_subscribes() {
    let fixture = Fixture::new().await;
    let nobody = fixture.user("nobody@example.com", &[]).await;
    let client = client_of(&fixture).await.with_api_key(TENANT_NAME, &nobody.api_key);

    let (feed, driver) = client.changes().expect("an API key signs the feed too");
    let running = tokio::spawn(driver.run());
    let mut companies = feed.subscribe_record_type(COMPANIES).expect("a valid path");
    let refused = tokio::time::timeout(WAIT, companies.live()).await.expect("an answer in time");
    let error = refused.expect_err("no role reads companies");
    assert!(matches!(error, ClientError::FeedRefused { .. }), "{error:?}");
    assert_eq!(error.code(), Some(ErrorCode::Forbidden));

    drop(companies);
    drop(feed);
    let stopped = tokio::time::timeout(WAIT, running).await.expect("the driver stops in time");
    stopped.expect("the driver did not panic").expect("a dropped feed is not an error");
    fixture.finish().await;
}

/// A write that names the version it read is made once; the same version again is refused and
/// changes nothing, by id and by name, until the record is read again.
#[tokio::test]
async fn a_client_writing_on_an_old_version_is_refused_and_can_read_again() {
    let fixture = Fixture::new().await;
    let manager = fixture.user("manager@example.com", &[SYSTEM_MANAGER]).await;
    let client = client_of(&fixture).await.with_api_key(TENANT_NAME, &manager.api_key);

    let created = client.create(COMPANIES, &company("Acme Ltd", "AL")).await.expect("create");
    let acme = fixture.company_id("Acme Ltd").await.expect("the company was made");
    let first = client.read_versioned(COMPANIES, RecordRef::Id(acme)).await.expect("read");
    assert!(first.version.is_some());
    assert_eq!(first.version, created.version);

    let target = RecordRef::Id(acme).expecting(first.version.as_ref());
    let other = client.update(COMPANIES, target, &abbr("ACME")).await.expect("the first write");
    assert_ne!(other.version, first.version);

    let late = client.update(COMPANIES, target, &abbr("LATE")).await.expect_err("a stale write");
    assert!(
        matches!(&late, ClientError::Api { error, .. } if error.code == ErrorCode::PreconditionFailed)
    );
    assert!(!late.outcome_unknown());
    let gone = client.delete(COMPANIES, target).await.expect_err("a stale delete");
    assert!(
        matches!(&gone, ClientError::Api { error, .. } if error.code == ErrorCode::PreconditionFailed)
    );

    let fresh = client.read_versioned(COMPANIES, RecordRef::Id(acme)).await.expect("read again");
    assert_eq!(fresh.data.get("abbr"), Some(&json!("ACME")));
    assert_eq!(fresh.version, other.version);
    let target = RecordRef::Id(acme).expecting(fresh.version.as_ref());
    client.update(COMPANIES, target, &abbr("LATE")).await.expect("a write on the fresh version");
    let target = RecordRef::Name("Acme Ltd").expecting(fresh.version.as_ref());
    let stale = client.delete(COMPANIES, target).await.expect_err("the version moved on");
    assert!(
        matches!(&stale, ClientError::Api { error, .. } if error.code == ErrorCode::PreconditionFailed)
    );
    client.delete(COMPANIES, RecordRef::Id(acme)).await.expect("a delete that expects nothing");
    assert_eq!(fixture.company_id("Acme Ltd").await, None);
    fixture.finish().await;
}
