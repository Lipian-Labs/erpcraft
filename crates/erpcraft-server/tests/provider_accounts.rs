// SPDX-License-Identifier: AGPL-3.0-only
//! Who may sign in through a provider, against a real Postgres and a made-up provider: the user
//! linked to that very person, a first sign-in while an administrator has linking open and the
//! verified email is the user's, and nobody else; and who may still use a password. Built only
//! with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/provider_setup.rs"]
mod provider_setup;

use axum::http::StatusCode;
use serde_json::json;

use common::db::{OTHER_TENANT, add_other_tenant};
use common::{PASSWORD, Reply, TENANT_NAME, User};
use provider_setup::fake::{EMAIL, OBJECT_ID};
use provider_setup::{Client, Stage, add_provider};

/// The other tenant's name (erpcraft-db's `add_other_tenant`).
const OTHER_TENANT_NAME: &str = "Other";

/// Signs `user` in with their password.
async fn with_password(stage: &Stage, user: &User) -> Reply {
    let body = json!({ "tenant": TENANT_NAME, "email": user.email, "password": PASSWORD });
    stage.post("/api/v1/auth/sign-in", &body).await
}

#[tokio::test]
async fn a_first_sign_in_links_the_user_while_linking_is_open() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    let client = Client::new('a');
    let unopened = stage.sign_in(&client, |_| {}).await;
    assert_eq!(client.error(&unopened), "not_linked", "an email alone links nobody");

    stage.open_linking(&user, 7).await;
    let code = client.code(&stage.sign_in(&client, |_| {}).await);
    let session = stage.exchange(TENANT_NAME, &client, &code).await;
    assert_eq!(session.status, StatusCode::OK, "{session:?}");

    // From now on the person is known by their id, whatever their email becomes.
    let renamed = stage.sign_in(&client, |claims| claims["email"] = json!("x@example.com")).await;
    client.code(&renamed);
    stage.finish().await;
}

#[tokio::test]
async fn a_closed_window_links_nobody() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.open_linking(&user, -1).await;
    let client = Client::new('a');
    assert_eq!(client.error(&stage.sign_in(&client, |_| {}).await), "not_linked");
    stage.finish().await;
}

#[tokio::test]
async fn an_email_that_is_not_verified_links_nobody() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.open_linking(&user, 7).await;
    let client = Client::new('a');
    let page = stage.sign_in(&client, |claims| claims["email_verified"] = json!(false)).await;
    assert_eq!(client.error(&page), "not_linked");
    stage.finish().await;
}

#[tokio::test]
async fn the_same_email_with_another_id_is_another_person() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.link(&user, OBJECT_ID).await;
    let client = Client::new('a');
    let page = stage.sign_in(&client, |claims| claims["oid"] = json!("object-of-bea")).await;
    assert_eq!(client.error(&page), "not_linked");
    stage.finish().await;
}

#[tokio::test]
async fn a_disabled_user_gets_no_code() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.link(&user, OBJECT_ID).await;
    let disabled =
        stage.fixture.auth.disable_user(user.principal.tenant_id, user.principal.user_id);
    disabled.await.unwrap();
    let client = Client::new('a');
    let word = client.error(&stage.sign_in(&client, |_| {}).await);
    assert!(["not_linked", "refused"].contains(&word.as_str()), "{word}");
    stage.finish().await;
}

#[tokio::test]
async fn with_passwords_off_only_a_local_administrator_uses_one() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    let administrator = stage.fixture.user("admin@example.com", &["System Manager"]).await;
    stage.link(&user, OBJECT_ID).await;
    assert_eq!(with_password(&stage, &user).await.status, StatusCode::OK);
    stage.passwords_only_for(&administrator).await;

    let methods = stage.methods(TENANT_NAME).await;
    assert_eq!(methods.body["data"]["password"], json!(false), "{methods:?}");
    let refused = with_password(&stage, &user).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    let allowed = with_password(&stage, &administrator).await;
    assert_eq!(allowed.status, StatusCode::OK, "{allowed:?}");
    let client = Client::new('a');
    client.code(&stage.sign_in(&client, |_| {}).await);
    stage.finish().await;
}

#[tokio::test]
async fn two_tenants_with_the_same_provider_do_not_cross() {
    let stage = Stage::new().await;
    let user = stage.fixture.user(EMAIL, &[]).await;
    stage.link(&user, OBJECT_ID).await;
    add_other_tenant(&stage.fixture.db).await;
    add_provider(&stage.fixture.db.pool, OTHER_TENANT, &stage.provider.issuer()).await;

    // The same person at the same provider has a user in one tenant only.
    let client = Client::new('a');
    let asked = stage.at_provider(OTHER_TENANT_NAME, &client).await;
    let page = stage.return_with(&asked, &stage.claims(&asked)).await;
    assert_eq!(client.error(&page), "not_linked");

    // A token made for one sign-in does not serve another that is under way.
    let (ours, theirs) = (Client::new('b'), Client::new('c'));
    let at_ours = stage.at_provider(TENANT_NAME, &ours).await;
    let at_theirs = stage.at_provider(OTHER_TENANT_NAME, &theirs).await;
    let crossed = stage.return_with(&at_theirs, &stage.claims(&at_ours)).await;
    assert_eq!(theirs.error(&crossed), "refused");

    // Nor does a code of one tenant give a session in the other.
    let code = ours.code(&stage.return_with(&at_ours, &stage.claims(&at_ours)).await);
    let elsewhere = stage.exchange(OTHER_TENANT_NAME, &ours, &code).await;
    assert_eq!(elsewhere.status, StatusCode::UNAUTHORIZED, "{elsewhere:?}");
    stage.finish().await;
}
