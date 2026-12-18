// SPDX-License-Identifier: AGPL-3.0-only
//! Setting two-factor sign-in up over the API as a person who signs in only through the tenant's
//! directory, against a real Postgres and the fake directory: the status names the directory's
//! password as the proof a set-up needs, their directory user name and password are needed, and
//! the directory checks them. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "common/directory_setup.rs"]
mod directory_setup;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use common::{Reply, User};
use directory_setup::fake::FakeEntry;
use directory_setup::{ANA, ANA_PASSWORD, BEA, BEA_ID, DirectoryStage};

const STATUS: &str = "/api/v1/two-factor";
const SETUP: &str = "/api/v1/two-factor/setup";
/// The server's two-factor key, 32 bytes as `openssl rand -hex 32` writes them.
const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const BEA_PASSWORD: &str = "bea-directory-password";

/// Sends `body` to the set-up route as `session`.
async fn set_up(stage: &DirectoryStage, session: &User, body: Value) -> Reply {
    stage.fixture.call(session, (Method::POST, SETUP), Some(&body)).await
}

#[tokio::test]
async fn a_person_without_a_password_here_needs_their_directory_one() {
    let stage = DirectoryStage::new().await;
    std::fs::write(stage.secrets.path().join("two-factor-key"), KEY).unwrap();
    stage.directory.put(FakeEntry::active(BEA_ID, BEA, BEA_PASSWORD));
    let (ana, session) = stage.ana_signed_in().await;
    let token = session["access_token"].as_str().unwrap().to_owned();
    let ana = User { api_key: token, ..ana };
    sqlx::query("DELETE FROM user_passwords").execute(&stage.fixture.db.pool).await.unwrap();

    let status = stage.fixture.call(&ana, (Method::GET, STATUS), None).await;
    let alone = set_up(&stage, &ana, json!({})).await;
    let wrong = json!({ "user_name": ANA, "current_password": "not the password" });
    let wrong = set_up(&stage, &ana, wrong).await;
    let beas = json!({ "user_name": BEA, "current_password": BEA_PASSWORD });
    let beas = set_up(&stage, &ana, beas).await;
    let right = json!({ "user_name": ANA, "current_password": ANA_PASSWORD });
    let right = set_up(&stage, &ana, right).await;
    stage.finish().await;

    assert_eq!(status.body["data"]["setup_proof"], "directory", "{status:?}");
    assert_eq!(alone.status, StatusCode::UNPROCESSABLE_ENTITY, "{alone:?}");
    let details = &alone.body["error"]["details"];
    assert_eq!(details[0]["field"], "user_name");
    assert_eq!(details[1]["field"], "current_password");
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{wrong:?}");
    assert_eq!(beas.status, StatusCode::UNAUTHORIZED, "{beas:?}");
    assert_eq!(beas.body["error"]["message"], wrong.body["error"]["message"]);
    assert_eq!(right.status, StatusCode::OK, "{right:?}");
    assert!(right.body["data"]["secret"].is_string(), "{right:?}");
}
