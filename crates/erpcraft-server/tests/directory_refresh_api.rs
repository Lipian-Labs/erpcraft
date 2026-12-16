// SPDX-License-Identifier: AGPL-3.0-only
//! A refresh of a session begun through a tenant's directory, against a real Postgres and a fake
//! Active Directory: it asks the directory first, and ends the session of an account disabled,
//! expired, locked or removed there; a directory that is down signs nobody out; a stolen refresh
//! token that was spent revokes the session without the directory being asked; and a password
//! session in the same tenant refreshes as before. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/directory_setup.rs"]
mod directory_setup;

use std::time::Duration;

use axum::http::StatusCode;
use futures_util::future::join_all;
use serde_json::{Value, json};

use common::{PASSWORD, TENANT_NAME};
use directory_setup::fake::{FakeEntry, FakeState};
use directory_setup::{ANA, ANA_ID, ANA_PASSWORD, DirectoryStage};

/// How many refreshes the server asks directories about at a time.
const PLACES: usize = 32;

fn refresh_token(session: &Value) -> &str {
    session["refresh_token"].as_str().unwrap()
}

#[tokio::test]
async fn an_open_account_refreshes_and_the_old_token_is_spent() {
    let stage = DirectoryStage::new().await;
    let (_, session) = stage.ana_signed_in().await;
    let fresh = stage.refresh(refresh_token(&session)).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    let read = stage.read_with(fresh.body["data"]["access_token"].as_str().unwrap()).await;
    assert_eq!(read.status, StatusCode::OK, "{read:?}");
    let spent = stage.refresh(refresh_token(&session)).await;
    assert_eq!(spent.status, StatusCode::UNAUTHORIZED, "{spent:?}");
    stage.finish().await;
}

#[tokio::test]
async fn an_account_closed_at_the_directory_ends_the_session_at_its_refresh() {
    for state in [FakeState::Disabled, FakeState::Expired, FakeState::Locked] {
        let stage = DirectoryStage::new().await;
        let (_, session) = stage.ana_signed_in().await;
        stage.directory.put(FakeEntry { state, ..FakeEntry::active(ANA_ID, ANA, ANA_PASSWORD) });
        let refused = stage.refresh(refresh_token(&session)).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{state:?}: {refused:?}");
        let read = stage.read_with(session["access_token"].as_str().unwrap()).await;
        assert_eq!(read.status, StatusCode::UNAUTHORIZED, "{state:?}: the session ended");
        stage.finish().await;
    }
}

#[tokio::test]
async fn an_account_removed_from_the_directory_ends_the_session() {
    let stage = DirectoryStage::new().await;
    let (_, session) = stage.ana_signed_in().await;
    stage.directory.remove(ANA_ID);
    let refused = stage.refresh(refresh_token(&session)).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    let read = stage.read_with(session["access_token"].as_str().unwrap()).await;
    assert_eq!(read.status, StatusCode::UNAUTHORIZED);
    stage.finish().await;
}

#[tokio::test]
async fn a_directory_that_is_down_signs_nobody_out() {
    let stage = DirectoryStage::new().await;
    let (_, session) = stage.ana_signed_in().await;
    stage.directory.stop();
    let fresh = stage.refresh(refresh_token(&session)).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_refresh_too_many_is_refused_for_now_and_its_token_stays_good() {
    let stage = DirectoryStage::new().await;
    let (_, waiting) = stage.ana_signed_in().await;
    let second = stage.sign_in(ANA, ANA_PASSWORD).await;
    let token = refresh_token(&second.body["data"]).to_owned();
    stage.directory.set_silent(true);
    let taken_before = stage.directory.connections();
    // As many refreshes as this server asks about at a time wait for a directory that is silent.
    let held = join_all((0..PLACES).map(|_| stage.refresh(refresh_token(&waiting))));
    let one_more = async {
        while stage.directory.connections() < taken_before + PLACES {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stage.refresh(&token).await
    };
    let refused = tokio::select! {
        _ = held => panic!("the refreshes did not wait"),
        refused = one_more => refused,
    };
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS, "{refused:?}");
    stage.directory.set_silent(false);
    let fresh = stage.refresh(&token).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    stage.finish().await;
}

#[tokio::test]
async fn a_spent_token_revokes_the_session_before_any_directory_is_asked() {
    let stage = DirectoryStage::new().await;
    let (_, session) = stage.ana_signed_in().await;
    let fresh = stage.refresh(refresh_token(&session)).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    let asked_before = stage.directory.requests().len();
    // Whoever stole the first token tries it: refused, and the session ends for both.
    let stolen = stage.refresh(refresh_token(&session)).await;
    assert_eq!(stolen.status, StatusCode::UNAUTHORIZED, "{stolen:?}");
    assert_eq!(stage.directory.requests().len(), asked_before, "the directory was not asked");
    let next = stage.refresh(refresh_token(&fresh.body["data"])).await;
    assert_eq!(next.status, StatusCode::UNAUTHORIZED, "{next:?}");
    let unknown = stage.refresh("krt_not-a-token").await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED, "{unknown:?}");
    assert_eq!(stage.directory.requests().len(), asked_before);
    stage.finish().await;
}

#[tokio::test]
async fn a_password_session_in_a_directory_tenant_refreshes_without_the_directory() {
    let stage = DirectoryStage::new().await;
    let administrator = stage.fixture.user("admin@example.com", &["System Manager"]).await;
    let body = json!({ "tenant": TENANT_NAME, "email": administrator.email, "password": PASSWORD });
    let signed_in = stage.post("/api/v1/auth/sign-in", &body).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{signed_in:?}");
    let asked_before = stage.directory.requests().len();
    let fresh = stage.refresh(refresh_token(&signed_in.body["data"])).await;
    assert_eq!(fresh.status, StatusCode::OK, "{fresh:?}");
    assert_eq!(stage.directory.requests().len(), asked_before);
    stage.finish().await;
}
