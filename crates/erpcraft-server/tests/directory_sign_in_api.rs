// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through a tenant's directory, against a real Postgres and a fake Active Directory
//! over LDAPS: the right password signs in and the session opens the API; a wrong or empty
//! password, an unknown name and a disabled user read alike; an account no user goes with; an
//! email that moved to another account; the first server down; the limits, parallel guesses
//! included; nothing counted while the directory is down; passwords off with a local
//! administrator still getting in; another base removing the links; and nothing secret in what
//! comes back. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/directory_setup.rs"]
mod directory_setup;

use axum::http::StatusCode;
use erpcraft_auth::limits::ACCOUNT_MAX_FAILURES;
use serde_json::json;

use common::{PASSWORD, Reply, TENANT_NAME};
use directory_setup::fake::{FakeDirectory, FakeEntry, FakeKind, FakeState};
use directory_setup::{
    ANA, ANA_EMAIL, ANA_ID, ANA_PASSWORD, BEA, BEA_ID, DirectoryStage, ISSUER, LABEL,
};

const UNAUTHENTICATED: (StatusCode, Option<&str>) =
    (StatusCode::UNAUTHORIZED, Some("UNAUTHENTICATED"));

fn status(reply: &Reply) -> (StatusCode, Option<&str>) {
    (reply.status, reply.code())
}

/// The message of a refusal, which must not say what was wrong.
fn message(reply: &Reply) -> &str {
    reply.body["error"]["message"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn the_right_password_signs_in_and_the_session_opens_the_api() {
    let stage = DirectoryStage::new().await;
    let methods = stage.methods().await;
    let provider = &methods.body["data"]["provider"];
    assert_eq!(provider["label"].as_str(), Some(LABEL));
    assert_eq!(provider["kind"].as_str(), Some("directory"));

    let (_, session) = stage.ana_signed_in().await;
    let read = stage.read_with(session["access_token"].as_str().unwrap()).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    // Typed as Windows users type it, the same person.
    let again = stage.sign_in("EXAMPLE\\ana", ANA_PASSWORD).await;
    assert_eq!(again.status, StatusCode::OK, "{again:?}");
    let upn = stage.sign_in(ANA_EMAIL, ANA_PASSWORD).await;
    assert_eq!(upn.status, StatusCode::OK, "{upn:?}");
    stage.finish().await;
}

#[tokio::test]
async fn every_refusal_reads_the_same() {
    let stage = DirectoryStage::new().await;
    let (user, _) = stage.ana_signed_in().await;
    let wrong = stage.sign_in(ANA, "wrong-password").await;
    let empty = stage.sign_in(ANA, "").await;
    let unknown = stage.sign_in("nobody", ANA_PASSWORD).await;
    let unknown_tenant = stage.sign_in_at("No such tenant", (ANA, ANA_PASSWORD)).await;
    let principal = user.principal;
    stage.fixture.auth.disable_user(principal.tenant_id, principal.user_id).await.unwrap();
    let disabled_user = stage.sign_in(ANA, ANA_PASSWORD).await;
    let bea = FakeEntry::active(BEA_ID, BEA, "p");
    stage.directory.put(FakeEntry { state: FakeState::Disabled, ..bea });
    let disabled_account = stage.sign_in(BEA, "p").await;
    let first = message(&wrong).to_owned();
    for reply in [&wrong, &empty, &unknown, &unknown_tenant, &disabled_user, &disabled_account] {
        assert_eq!(status(reply), UNAUTHENTICATED, "{reply:?}");
        assert_eq!(message(reply), first, "{reply:?}");
    }
    stage.finish().await;
}

#[tokio::test]
async fn a_right_password_with_no_user_is_not_linked_and_counts_towards_the_limit() {
    let stage = DirectoryStage::new().await;
    // Ana has no ERPCraft user, so her account goes with nobody.
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let reply = stage.sign_in(ANA, ANA_PASSWORD).await;
        assert_eq!(status(&reply), (StatusCode::FORBIDDEN, Some("FORBIDDEN")), "{reply:?}");
    }
    let locked = stage.sign_in(ANA, ANA_PASSWORD).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS, "{locked:?}");
    assert!(locked.header("retry-after").is_some(), "{locked:?}");
    stage.finish().await;
}

#[tokio::test]
async fn an_email_that_moved_to_another_account_opens_nothing() {
    let stage = DirectoryStage::new().await;
    let (user, _) = stage.ana_signed_in().await;
    // Bea's entry now has Ana's mail; even with linking open for Ana, her user stays Ana's.
    let mut bea = FakeEntry::active(BEA_ID, BEA, "bea-password");
    bea.mails = vec![ANA_EMAIL.to_owned()];
    stage.directory.put(bea);
    stage.open_linking(&user).await;
    let reply = stage.sign_in(BEA, "bea-password").await;
    assert_eq!(reply.code(), Some("FORBIDDEN"), "{reply:?}");
    // And Ana with no mail at all is still Ana.
    let ana = FakeEntry::active(ANA_ID, ANA, ANA_PASSWORD);
    stage.directory.put(FakeEntry { mails: Vec::new(), ..ana });
    assert_eq!(stage.sign_in(ANA, ANA_PASSWORD).await.status, StatusCode::OK);
    stage.finish().await;
}

#[tokio::test]
async fn the_next_server_answers_when_the_first_is_down() {
    let down = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let gone = down.server();
    down.stop();
    let directory = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let servers = vec![gone, directory.server()];
    let stage = DirectoryStage::with(directory, &servers).await;
    stage.ana_signed_in().await;
    stage.finish().await;
}

#[tokio::test]
async fn a_directory_that_is_down_is_unavailable_and_counts_nothing() {
    let stage = DirectoryStage::new().await;
    let (_, _) = stage.ana_signed_in().await;
    stage.directory.stop();
    for _ in 0..ACCOUNT_MAX_FAILURES.saturating_add(2) {
        let reply = stage.sign_in(ANA, "a-guess").await;
        assert_eq!(status(&reply), (StatusCode::SERVICE_UNAVAILABLE, Some("UNAVAILABLE")));
    }
    let failures = "SELECT count(*) FROM sign_in_attempts WHERE outcome <> 'succeeded'";
    let attempts: i64 =
        sqlx::query_scalar(failures).fetch_one(&stage.fixture.db.pool).await.unwrap();
    assert_eq!(attempts, 0);
    assert_eq!(stage.fixture.db.count("directory_sign_ins").await, 0);
    stage.finish().await;
}

#[tokio::test]
async fn parallel_guesses_reach_the_directory_no_more_often_than_the_limit() {
    let stage = DirectoryStage::new().await;
    let guess = || stage.sign_in(ANA, "a-guess");
    let replies =
        tokio::join!(guess(), guess(), guess(), guess(), guess(), guess(), guess(), guess());
    let (a, b, c, d, e, f, g, h) = replies;
    let replies = [a, b, c, d, e, f, g, h];
    let refused = replies.iter().filter(|reply| reply.status == StatusCode::UNAUTHORIZED).count();
    let held_back =
        replies.iter().filter(|reply| reply.status == StatusCode::TOO_MANY_REQUESTS).count();
    let limit = usize::try_from(ACCOUNT_MAX_FAILURES).unwrap();
    assert_eq!((refused, held_back), (limit, replies.len().saturating_sub(limit)), "{replies:?}");
    assert_eq!(stage.people_binds(), limit, "each guess past the limit asked nothing");
    // And the right password now waits too.
    assert_eq!(stage.sign_in(ANA, ANA_PASSWORD).await.status, StatusCode::TOO_MANY_REQUESTS);
    stage.finish().await;
}

#[tokio::test]
async fn with_passwords_off_a_local_administrator_still_gets_in() {
    let stage = DirectoryStage::new().await;
    let (ana, _) = stage.ana_signed_in().await;
    let administrator = stage.fixture.user("admin@example.com", &["System Manager"]).await;
    stage.passwords_only_for(&administrator).await;
    let with_password = async |email: &str| {
        let body = json!({ "tenant": TENANT_NAME, "email": email, "password": PASSWORD });
        stage.post("/api/v1/auth/sign-in", &body).await
    };
    assert_eq!(with_password(&ana.email).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(with_password(&administrator.email).await.status, StatusCode::OK);
    assert_eq!(stage.methods().await.body["data"]["password"], json!(false));
    assert_eq!(stage.sign_in(ANA, ANA_PASSWORD).await.status, StatusCode::OK);
    stage.finish().await;
}

#[tokio::test]
async fn another_base_removes_the_links_and_ends_the_sessions() {
    let stage = DirectoryStage::new().await;
    let (_, session) = stage.ana_signed_in().await;
    let servers = vec![stage.directory.server()];
    let set = stage.set_directory(&servers, "ou=people,dc=example,dc=com").await;
    assert_eq!(set.unlinked.len(), 1);
    let read = stage.read_with(session["access_token"].as_str().unwrap()).await;
    assert_eq!(read.status, StatusCode::UNAUTHORIZED, "{read:?}");
    // Back to the first base, Ana is a stranger until linking is opened again.
    stage.set_directory(&servers, FakeDirectory::BASE_DN).await;
    assert_eq!(stage.sign_in(ANA, ANA_PASSWORD).await.code(), Some("FORBIDDEN"));
    stage.finish().await;
}

#[tokio::test]
async fn the_routes_of_one_kind_refuse_a_tenant_of_the_other() {
    let stage = DirectoryStage::new().await;
    // A directory tenant has nothing to open in the browser.
    let body = json!({
        "tenant": TENANT_NAME,
        "port": 49_152,
        "state": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
    });
    let started = stage.post("/api/v1/auth/provider/start", &body).await;
    assert_eq!(status(&started), (StatusCode::NOT_FOUND, Some("NOT_FOUND")), "{started:?}");
    // A tenant without a directory has none to sign in at.
    sqlx::raw_sql("DELETE FROM sign_in_directories; DELETE FROM sign_in_providers")
        .execute(&stage.fixture.db.pool)
        .await
        .unwrap();
    let none = stage.sign_in(ANA, ANA_PASSWORD).await;
    assert_eq!(status(&none), (StatusCode::NOT_FOUND, Some("NOT_FOUND")), "{none:?}");
    assert_eq!(stage.people_binds(), 0);
    stage.finish().await;
}

#[tokio::test]
async fn nothing_secret_comes_back_or_reaches_the_directory_in_plain() {
    let stage = DirectoryStage::new().await;
    let (_, _) = stage.ana_signed_in().await;
    stage.directory.stop();
    let down = stage.sign_in(ANA, "a-secret-guess").await;
    let wrong = {
        let plain = FakeDirectory::start_plain().await;
        stage.set_directory(&[plain.server()], FakeDirectory::BASE_DN).await;
        let reply = stage.sign_in(ANA, "a-secret-guess").await;
        assert!(plain.binds().is_empty(), "no bind is sent without TLS");
        plain.stop();
        reply
    };
    for reply in [&down, &wrong] {
        let text = reply.body.to_string();
        let secrets = [
            "a-secret-guess",
            ANA_ID,
            FakeDirectory::BIND_PASSWORD,
            FakeDirectory::BIND_DN,
            ISSUER,
        ];
        for secret in secrets {
            assert!(!text.contains(secret), "{text}");
        }
    }
    stage.finish().await;
}
