// SPDX-License-Identifier: AGPL-3.0-only
//! erpcraft-auth's agent keys against the migrated database
//! (`migrations/20261224090000_agent_keys.sql`, #98): a right key gives its user and whether it
//! may write; an unknown, revoked or other tenant's key and a disabled user's are refused; an API
//! key is no agent key, nor the reverse; only the hash is stored; and the application role may
//! authenticate a key but not make, change or remove one. Built only with
//! `--features postgres-tests`.
//!
//! Keys are made and revoked through the test database's superuser pool, as the set-up program
//! does as the tables' owner, and authenticated through a pool acting as the application role.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::Arc;

use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::user::{NewUser, UserType};
use erpcraft_auth::{
    AgentKey, AgentKeyId, AuthError, AuthService, Principal, TenantId, TokenRefusal, UserId,
};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Executor};

use common::{
    APP_ROLE, CHECK_VIOLATION, INSUFFICIENT_PRIVILEGE, OTHER_TENANT, TENANT, TestDb,
    add_other_tenant, sqlstate,
};

const HERE: TenantId = TenantId(TENANT);
const ELSEWHERE: TenantId = TenantId(OTHER_TENANT);

/// A migrated database with one user, the service as the owner and as the application.
struct Fixture {
    db: TestDb,
    app_pool: PgPool,
    owner: AuthService,
    app: AuthService,
    user: UserId,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let app_pool = PgPoolOptions::new()
            .max_connections(2)
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    conn.execute(AssertSqlSafe(format!("SET ROLE {APP_ROLE}"))).await?;
                    Ok(())
                })
            })
            .connect_with(db.admin.clone().database(&db.name))
            .await
            .expect("connect as the application role");
        let clock = Arc::new(SystemClock);
        let owner = AuthService::new(db.pool.clone(), clock.clone()).expect("the owner's service");
        let app = AuthService::new(app_pool.clone(), clock).expect("the application's service");
        let new_user = NewUser {
            email: "ana@example.com",
            full_name: "Ana Lopez",
            language: None,
            time_zone: None,
            user_type: UserType::Staff,
        };
        let user = owner.create_user(HERE, &new_user).await.expect("create the user");
        Self { db, app_pool, owner, app, user }
    }

    async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }
}

/// The refusal inside a token error, or a failure naming what came instead.
fn refusal<T: std::fmt::Debug>(result: Result<T, AuthError>) -> TokenRefusal {
    match result {
        Err(AuthError::TokenRefused(refusal)) => refusal,
        other => panic!("expected a refused key, got {other:?}"),
    }
}

#[tokio::test]
async fn a_right_key_gives_its_user_and_whether_it_may_write() {
    let f = Fixture::new().await;
    let principal = Principal { tenant_id: HERE, user_id: f.user };
    for may_write in [false, true] {
        let made = f.owner.create_agent_key(HERE, f.user, " Assistant ", may_write).await.unwrap();
        assert!(made.key.expose().starts_with("kag_"));
        let found = f.app.authenticate_agent_key(HERE, made.key.expose()).await.unwrap();
        assert_eq!(found, (principal, AgentKey { id: made.id, may_write }));
    }
    f.finish().await;
}

#[tokio::test]
async fn an_unknown_or_malformed_key_is_refused() {
    let f = Fixture::new().await;
    for presented in [format!("kag_{}", "a".repeat(64)), "kag_".to_owned(), String::new()] {
        let refused = f.app.authenticate_agent_key(HERE, &presented).await;
        assert_eq!(refusal(refused), TokenRefusal::Unknown, "{presented:?}");
    }
    f.finish().await;
}

#[tokio::test]
async fn a_revoked_key_is_refused_and_the_users_other_key_is_not() {
    let f = Fixture::new().await;
    let gone = f.owner.create_agent_key(HERE, f.user, "Old", false).await.unwrap();
    let kept = f.owner.create_agent_key(HERE, f.user, "New", false).await.unwrap();
    f.owner.revoke_agent_key(HERE, gone.id).await.unwrap();
    let refused = f.app.authenticate_agent_key(HERE, gone.key.expose()).await;
    assert_eq!(refusal(refused), TokenRefusal::Revoked);
    assert!(f.app.authenticate_agent_key(HERE, kept.key.expose()).await.is_ok());

    let mut conn = f.db.pool.acquire().await.unwrap();
    let before = f.owner.list_agent_keys_on(&mut conn, HERE).await.unwrap();
    f.owner.revoke_agent_key(HERE, gone.id).await.expect("revoking again is no error");
    let after = f.owner.list_agent_keys_on(&mut conn, HERE).await.unwrap();
    drop(conn);
    assert_eq!(after, before, "the first revocation's time is kept");
    let shown: Vec<_> =
        after.iter().map(|key| (key.id, key.label.as_str(), key.revoked.is_some())).collect();
    assert_eq!(shown, [(gone.id, "Old", true), (kept.id, "New", false)]);
    let missing = f.owner.revoke_agent_key(HERE, AgentKeyId(i64::MAX)).await;
    assert!(matches!(missing, Err(AuthError::NotFound)), "{missing:?}");
    f.finish().await;
}

#[tokio::test]
async fn a_disabled_users_key_is_refused_until_they_are_enabled() {
    let f = Fixture::new().await;
    let made = f.owner.create_agent_key(HERE, f.user, "Assistant", false).await.unwrap();
    f.owner.disable_user(HERE, f.user).await.unwrap();
    let refused = f.app.authenticate_agent_key(HERE, made.key.expose()).await;
    assert_eq!(refusal(refused), TokenRefusal::UserDisabled);
    f.owner.enable_user(HERE, f.user).await.unwrap();
    assert!(f.app.authenticate_agent_key(HERE, made.key.expose()).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn another_tenants_key_is_unknown_and_cannot_be_made_or_revoked_from_here() {
    let f = Fixture::new().await;
    add_other_tenant(&f.db).await;
    let made = f.owner.create_agent_key(HERE, f.user, "Assistant", false).await.unwrap();
    let refused = f.app.authenticate_agent_key(ELSEWHERE, made.key.expose()).await;
    assert_eq!(refusal(refused), TokenRefusal::Unknown);
    let revoked = f.owner.revoke_agent_key(ELSEWHERE, made.id).await;
    assert!(matches!(revoked, Err(AuthError::NotFound)), "{revoked:?}");
    let for_stranger = f.owner.create_agent_key(ELSEWHERE, f.user, "Assistant", false).await;
    assert!(matches!(for_stranger, Err(AuthError::NotFound)), "{for_stranger:?}");
    assert!(f.app.authenticate_agent_key(HERE, made.key.expose()).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn an_api_key_is_no_agent_key_and_an_agent_key_no_api_key_or_access_token() {
    let f = Fixture::new().await;
    let agent = f.owner.create_agent_key(HERE, f.user, "Assistant", true).await.unwrap();
    let api = f.app.create_api_key(HERE, f.user, "Brake press 2").await.unwrap();
    let as_agent = f.app.authenticate_agent_key(HERE, api.key.expose()).await;
    assert_eq!(refusal(as_agent), TokenRefusal::Unknown);
    let as_api = f.app.authenticate_api_key(HERE, agent.key.expose()).await;
    assert_eq!(refusal(as_api), TokenRefusal::Unknown);
    let as_access = f.app.authenticate(HERE, agent.key.expose()).await;
    assert_eq!(refusal(as_access), TokenRefusal::Unknown);
    f.finish().await;
}

#[tokio::test]
async fn only_the_hash_of_a_key_is_stored() {
    let f = Fixture::new().await;
    let made = f.owner.create_agent_key(HERE, f.user, "Assistant", false).await.unwrap();
    let by_hash: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_keys WHERE key_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind(made.key.expose())
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(by_hash, 1);
    let row: String = sqlx::query_scalar("SELECT k::text FROM agent_keys AS k")
        .fetch_one(&f.db.pool)
        .await
        .unwrap();
    let digits = made.key.expose().strip_prefix("kag_").unwrap();
    assert!(!row.contains(digits), "the row holds the key");
    f.finish().await;
}

#[tokio::test]
async fn a_label_that_is_empty_too_long_or_breaks_a_line_is_refused() {
    let f = Fixture::new().await;
    for label in ["  ", "one\ntwo", "x".repeat(141).as_str()] {
        let refused = f.owner.create_agent_key(HERE, f.user, label, false).await;
        assert!(matches!(refused, Err(AuthError::InvalidAgentKeyLabel)), "{refused:?}");
    }
    assert_eq!(f.db.count("agent_keys").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn the_application_role_may_not_make_change_or_remove_a_key() {
    let f = Fixture::new().await;
    let made = f.owner.create_agent_key(HERE, f.user, "Assistant", false).await.unwrap();
    for refused in [
        f.app.create_agent_key(HERE, f.user, "Forged", true).await.map(|_| ()),
        f.app.revoke_agent_key(HERE, made.id).await,
    ] {
        let Err(AuthError::Database(error)) = refused else {
            panic!("expected a database refusal, got {refused:?}")
        };
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    }
    let mut app = f.db.connect_as_app().await;
    for statement in [
        "UPDATE agent_keys SET may_write = true WHERE tenant_id = $1",
        "DELETE FROM agent_keys WHERE tenant_id = $1",
    ] {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut app).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    drop(app);
    let (_, key) = f.app.authenticate_agent_key(HERE, made.key.expose()).await.unwrap();
    assert!(!key.may_write);
    f.finish().await;
}

#[tokio::test]
async fn the_checks_refuse_a_hash_of_another_length() {
    let f = Fixture::new().await;
    let error = sqlx::query(
        "INSERT INTO agent_keys (tenant_id, user_id, label, key_hash, created_at) \
         VALUES ($1, $2, 'Assistant', '\\x00', now())",
    )
    .bind(TENANT)
    .bind(f.user.0)
    .execute(&f.db.pool)
    .await
    .expect_err("a one-byte hash");
    assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION));
    f.finish().await;
}
