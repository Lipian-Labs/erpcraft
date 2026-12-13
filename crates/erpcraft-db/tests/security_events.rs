// SPDX-License-Identifier: AGPL-3.0-only
//! The security events table against the migrated database
//! (`migrations/20261221090000_security_events.sql`): erpcraft-audit's `record_security_event`
//! runs through the application role and writes one row per event with the users and the kind
//! it was given; the table is insert-only by grant and by trigger, the time is the database's,
//! and its checks refuse an unknown event and a change or reset whose actor does not fit it.
//! Built only with `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-audit, because they need this crate's migrated test
//! databases (`common`), as `audit_log.rs` does.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{AuditLogError, SecurityEvent, record_security_event};
use erpcraft_auth::{TenantId, UserId};
use sqlx::PgConnection;

use common::{
    CHECK_VIOLATION, INSUFFICIENT_PRIVILEGE, RESTRICT_VIOLATION, TENANT, TestDb, sqlstate,
};

/// The user whose password is set (no row needed: the table has no foreign key to users).
const USER: UserId = UserId(7);
/// The administrator who resets it.
const ADMIN: UserId = UserId(3);

/// The stored rows of `TENANT`: event, user, actor, in order.
async fn rows(conn: &mut PgConnection) -> Vec<(String, i64, i64)> {
    sqlx::query_as(
        "SELECT event, user_id, actor_user_id FROM security_events \
          WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(TENANT)
    .fetch_all(conn)
    .await
    .expect("read the security events")
}

/// The SQLSTATE of a refused write through erpcraft-audit.
fn refused(result: Result<(), AuditLogError>) -> Option<String> {
    match result {
        Err(AuditLogError::Database(error)) => sqlstate(&error),
        other => panic!("expected a database refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn each_event_leaves_one_row_with_its_kind_target_and_actor() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let tenant = TenantId(TENANT);
    let changed = SecurityEvent::PasswordChanged { user: USER };
    record_security_event(&mut conn, tenant, changed).await.expect("record a change");
    let reset = SecurityEvent::PasswordReset { user: USER, by: ADMIN };
    record_security_event(&mut conn, tenant, reset).await.expect("record a reset");
    let expected = vec![
        ("password_changed".to_owned(), USER.0, USER.0),
        ("password_reset".to_owned(), USER.0, ADMIN.0),
    ];
    assert_eq!(rows(&mut conn).await, expected);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_reset_of_ones_own_password_and_an_unknown_event_are_refused() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let tenant = TenantId(TENANT);
    let own_reset = SecurityEvent::PasswordReset { user: USER, by: USER };
    let refusal = refused(record_security_event(&mut conn, tenant, own_reset).await);
    assert_eq!(refusal.as_deref(), Some(CHECK_VIOLATION));
    let statements = [
        // A change made by someone else.
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
         VALUES ($1, 'password_changed', 7, 3)",
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
         VALUES ($1, 'password_shown', 7, 7)",
    ];
    for statement in statements {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    assert_eq!(db.count("security_events").await, 0);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_role_may_only_read_and_append_and_the_trigger_refuses_everyone() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let event = SecurityEvent::PasswordChanged { user: USER };
    record_security_event(&mut conn, TenantId(TENANT), event).await.expect("record a change");
    let changes = [
        "UPDATE security_events SET actor_user_id = 3 WHERE tenant_id = $1",
        "DELETE FROM security_events WHERE tenant_id = $1",
        // Sets the time, which only the database may.
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id, recorded_at) \
         VALUES ($1, 'password_changed', 7, 7, now() - interval '1 day')",
    ];
    for statement in changes {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    let truncate = sqlx::query("TRUNCATE security_events").execute(&mut conn).await;
    let error = truncate.expect_err("truncate");
    assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    // The superuser holds every privilege; the trigger still refuses, even a change of no row.
    for statement in [
        "UPDATE security_events SET actor_user_id = 3 WHERE tenant_id = $1",
        "DELETE FROM security_events WHERE tenant_id = $1",
        "DELETE FROM security_events WHERE tenant_id = $1 AND false",
    ] {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&db.pool).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(RESTRICT_VIOLATION), "{statement}");
    }
    let truncate = sqlx::query("TRUNCATE security_events").execute(&db.pool).await;
    let error = truncate.expect_err("truncate");
    assert_eq!(sqlstate(&error).as_deref(), Some(RESTRICT_VIOLATION));
    assert_eq!(db.count("security_events").await, 1);
    drop(conn);
    db.drop_db().await;
}
