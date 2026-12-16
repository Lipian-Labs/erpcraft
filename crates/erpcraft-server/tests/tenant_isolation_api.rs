// SPDX-License-Identifier: AGPL-3.0-only
//! Two tenants over an app whose pool holds one connection (#21), against a real Postgres: their
//! requests take turns on that connection, and each sees only its own records and sign-ins. Every
//! transaction sets its tenant for itself and Postgres forgets it at the end, so a setting left
//! behind on the connection would show here: as the other tenant's rows in a list, or as rows
//! seen between requests, when nothing has set a tenant. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::num::NonZeroU32;

use axum::http::{Method, StatusCode};
use erpcraft_server::{Config, PoolSettings};
use serde_json::{Value, json};

use common::db::{OTHER_TENANT, add_other_tenant};
use common::{Fixture, PASSWORD, TENANT, TENANT_NAME, US, User, request};

/// The other tenant's name (erpcraft-db's `add_other_tenant`).
const OTHER_TENANT_NAME: &str = "Other";

const COMPANIES: &str = "/api/v1/companies";
const SIGN_IN: &str = "/api/v1/auth/sign-in";
const SYSTEM_MANAGER: &str = "System Manager";

/// One email in both tenants: each tenant's user is its own.
const EMAIL: &str = "ana@example.com";

/// How many times the two tenants take turns.
const TURNS: usize = 3;

fn company(name: &str, abbr: &str) -> Value {
    json!({ "company_name": name, "abbr": abbr, "country": US, "default_currency": "USD" })
}

fn names(reply: &common::Reply) -> Vec<String> {
    reply.body["data"]
        .as_array()
        .expect("a list's data is an array")
        .iter()
        .map(|record| record["company_name"].as_str().unwrap().to_owned())
        .collect()
}

/// The app over a pool of one connection, the seeded tenant and the other, and a System Manager
/// of each with the same email.
async fn two_tenants_over_one_connection() -> (Fixture, User, User) {
    let settings = PoolSettings { max_connections: NonZeroU32::MIN, ..PoolSettings::default() };
    let fixture = Fixture::with_pool(Config::default(), settings).await;
    fixture.state.stop_cleanup();
    add_other_tenant(&fixture.db).await;
    let ours = fixture.user(EMAIL, &[SYSTEM_MANAGER]).await;
    let other = (OTHER_TENANT, OTHER_TENANT_NAME);
    let theirs = fixture.user_in(other, (EMAIL, &[SYSTEM_MANAGER])).await;
    (fixture, ours, theirs)
}

/// The pool's one connection between requests: no tenant is set on it, so row-level security
/// shows it no tenant's rows.
async fn assert_nothing_left_on_the_connection(fixture: &Fixture) {
    let mut conn = fixture.pool.acquire().await.expect("the pool's one connection");
    let setting: String =
        sqlx::query_scalar("SELECT coalesce(current_setting('erpcraft.tenant_id', true), '')")
            .fetch_one(&mut *conn)
            .await
            .expect("read the setting");
    assert_eq!(setting, "");
    for table in ["SELECT count(*) FROM company", "SELECT count(*) FROM user_sessions"] {
        let seen: i64 = sqlx::query_scalar(table).fetch_one(&mut *conn).await.expect("count");
        assert_eq!(seen, 0, "{table}");
    }
}

/// `user`'s access token from a password sign-in at their tenant.
async fn signed_in(fixture: &Fixture, user: &User) -> String {
    let body = json!({ "tenant": user.tenant_name, "email": user.email, "password": PASSWORD });
    let reply = fixture.send(request(None, (Method::POST, SIGN_IN), (Some(&body), None))).await;
    assert_eq!(reply.status, StatusCode::OK, "{reply:?}");
    reply.body["data"]["access_token"].as_str().unwrap().to_owned()
}

/// `user` naming the other tenant than their own.
fn at_the_other_tenant(user: &User) -> User {
    let other = if user.principal.tenant_id.0 == TENANT { OTHER_TENANT_NAME } else { TENANT_NAME };
    User { tenant_name: other.to_owned(), ..user.clone() }
}

#[tokio::test]
async fn two_tenants_taking_turns_on_one_connection_each_see_only_their_own_records() {
    let (fixture, ours, theirs) = two_tenants_over_one_connection().await;
    for (user, name, abbr) in [(&ours, "Our Co", "OU"), (&theirs, "Their Co", "TH")] {
        let body = company(name, abbr);
        let made = fixture.write(user, (Method::POST, COMPANIES), (Some(&body), "make")).await;
        assert_eq!(made.status, StatusCode::CREATED, "{made:?}");
    }
    for _ in 0..TURNS {
        let listed = fixture.call(&ours, (Method::GET, COMPANIES), None).await;
        assert_eq!(names(&listed), ["Test Co", "Other Co", "Our Co"], "{listed:?}");
        let listed = fixture.call(&theirs, (Method::GET, COMPANIES), None).await;
        assert_eq!(names(&listed), ["Their Co"], "{listed:?}");
    }
    let ours_by_name = "/api/v1/companies/Our%20Co";
    let missing = fixture.call(&theirs, (Method::GET, ours_by_name), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{missing:?}");
    let theirs_by_name = "/api/v1/companies/Their%20Co";
    let missing = fixture.call(&ours, (Method::GET, theirs_by_name), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{missing:?}");
    assert_nothing_left_on_the_connection(&fixture).await;
    fixture.finish().await;
}

#[tokio::test]
async fn sign_ins_of_one_email_in_two_tenants_taking_turns_stay_apart() {
    let (fixture, ours, theirs) = two_tenants_over_one_connection().await;
    let mut sessions = Vec::new();
    for _ in 0..TURNS {
        for user in [&ours, &theirs] {
            let token = signed_in(&fixture, user).await;
            sessions.push(User { api_key: token, ..user.clone() });
        }
    }
    for session in &sessions {
        let own = fixture.call(session, (Method::GET, COMPANIES), None).await;
        assert_eq!(own.status, StatusCode::OK, "{own:?}");
        let elsewhere = at_the_other_tenant(session);
        let refused = fixture.call(&elsewhere, (Method::GET, COMPANIES), None).await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED, "{refused:?}");
    }
    let per_user: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT tenant_id, user_id, count(*) FROM user_sessions \
          GROUP BY tenant_id, user_id ORDER BY tenant_id",
    )
    .fetch_all(&fixture.db.pool)
    .await
    .unwrap();
    let turns = i64::try_from(TURNS).unwrap();
    let expected = [ours.principal, theirs.principal].map(|p| (p.tenant_id.0, p.user_id.0, turns));
    assert_eq!(per_user, expected);
    assert_nothing_left_on_the_connection(&fixture).await;
    fixture.finish().await;
}
