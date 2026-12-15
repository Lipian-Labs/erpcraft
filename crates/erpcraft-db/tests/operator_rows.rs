// SPDX-License-Identifier: AGPL-3.0-only
//! An operator's rows against the migrated database
//! (`migrations/20261223090000_operator_actor.sql`): erpcraft-audit's `record_by_operator`,
//! `record_tenant_created` and `record_password_set_by_operator` write the program and the
//! operating-system account next to the change; only the tables' owner may, never the
//! application role; the checks refuse a row whose actor does not fit; and the migration runs
//! over the rows a database of before it holds, leaving them as they were.
//! An agent key made or revoked (`migrations/20261224090000_agent_keys.sql`) leaves a security
//! event the same way. Built only with `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-audit, because they need this crate's migrated test
//! databases (`common`), as `audit_log.rs` does.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{
    Actor, AgentKeyChange, AgentKeyEvent, AuditLogError, Entry, Operator,
    record_agent_key_by_operator, record_by_operator, record_password_set_by_operator,
    record_tenant_created,
};
use erpcraft_auth::{AgentKeyId, TenantId, UserId};
use erpcraft_core::audit::{Event, Record, Values};
use serde_json::{Value, json};
use sqlx::PgConnection;

use common::{CHECK_VIOLATION, INSUFFICIENT_PRIVILEGE, TENANT, TestDb, sqlstate};

/// The program the operator runs, as its rows name it.
const PROGRAM: &str = "erpcraft_admin";
/// The operating-system account of the operator.
const OS_USER: &str = "EXAMPLE\\ana";
/// The user the operator acts on (no row needed: neither table has a foreign key to users).
const USER: UserId = UserId(7);

/// The migration just before `20261223090000_operator_actor.sql`.
const BEFORE_OPERATOR_ACTOR: i64 = 20_261_222_090_000;

/// A tenant, one audit row and both kinds of security event, as a database of before the
/// migration holds them.
const EARLIER_ROWS: &str = "\
    INSERT INTO tenants (name) VALUES ('Earlier tenant'); \
    INSERT INTO audit_log (tenant_id, record_type, record_id, operation, system_actor, changes) \
    VALUES ((SELECT id FROM tenants), 'company', 101, 'create', 'seeding', '{\"fields\": []}'); \
    INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
    VALUES ((SELECT id FROM tenants), 'password_changed', 7, 7), \
           ((SELECT id FROM tenants), 'password_reset', 7, 3);";

/// An audit row's actor and record: user, system actor, account, record type, record id, record
/// name, operation, changes.
type AuditRow =
    (Option<i64>, Option<String>, Option<String>, String, i64, Option<String>, String, String);

/// A security event's kind, user and actor: event, user, acting user, system actor, account.
type EventRow = (String, i64, Option<i64>, Option<String>, Option<String>);

fn operator() -> Operator {
    Operator::new(PROGRAM, OS_USER).expect("an operator")
}

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

async fn audit_rows(conn: &mut PgConnection) -> Vec<AuditRow> {
    sqlx::query_as(
        "SELECT user_id, system_actor, os_user, record_type, record_id, record_name, operation, \
                changes::text \
           FROM audit_log ORDER BY id",
    )
    .fetch_all(conn)
    .await
    .expect("read the audit rows")
}

async fn event_rows(conn: &mut PgConnection) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT event, user_id, actor_user_id, system_actor, os_user \
           FROM security_events ORDER BY id",
    )
    .fetch_all(conn)
    .await
    .expect("read the security events")
}

/// `changes` (a row's JSON text) as a value, so key order and spacing do not matter.
fn parsed(changes: &str) -> Value {
    serde_json::from_str(changes).expect("the changes are JSON")
}

#[tokio::test]
async fn an_operators_rows_name_the_program_and_the_account() {
    let db = TestDb::new().await;
    let mut owner = db.pool.acquire().await.expect("a connection");
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let (operator, tenant) = (operator(), TenantId(TENANT));
    let (old, new) = (values(json!({"enabled": true})), values(json!({"enabled": false})));
    let (old, new) = (
        Record { name: "ana@example.com", values: &old },
        Record { name: "ana@example.com", values: &new },
    );
    let entry = Entry {
        tenant,
        actor: operator.actor(),
        agent: None,
        record_type: "user",
        record_id: USER.0,
        event: Event::Change { old, new },
    };
    let disabled = record_by_operator(&mut owner, &schema, (&entry, &operator)).await;
    disabled.expect("record the change").expect("a row: a field changed");
    record_tenant_created(&mut owner, (tenant, "Test tenant"), &operator)
        .await
        .expect("record the tenant");
    record_password_set_by_operator(&mut owner, (tenant, USER), &operator)
        .await
        .expect("record the password set");
    let audit = audit_rows(&mut owner).await;
    let events = event_rows(&mut owner).await;
    drop(owner);
    db.drop_db().await;

    let actor = (None, Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()));
    // A user is named by their email, a personal field: the row keeps no record name.
    let change = &audit[0];
    assert_eq!((change.0, change.1.clone(), change.2.clone()), actor);
    assert_eq!((change.3.as_str(), change.4, change.5.as_deref()), ("user", USER.0, None));
    assert_eq!(change.6, "change");
    let enabled = json!({"kind": "value", "field": "enabled", "old": true, "new": false});
    assert_eq!(parsed(&change.7), json!({"fields": [enabled], "rows": []}));
    let created = &audit[1];
    assert_eq!((created.0, created.1.clone(), created.2.clone()), actor);
    let record = (created.3.as_str(), created.4, created.5.as_deref());
    assert_eq!(record, ("tenants", TENANT, Some("Test tenant")));
    assert_eq!(created.6, "create");
    let named = json!({"kind": "value", "field": "name", "old": null, "new": "Test tenant"});
    assert_eq!(parsed(&created.7), json!({"fields": [named], "rows": []}));
    assert_eq!(audit.len(), 2);
    let reset = ("password_reset".to_owned(), USER.0, None);
    assert_eq!(events, [(reset.0, reset.1, reset.2, actor.1, actor.2)]);
}

/// `change` made to key 5 of [`USER`].
fn agent_key_event(change: AgentKeyChange) -> AgentKeyEvent {
    AgentKeyEvent { tenant: TenantId(TENANT), user: USER, key: AgentKeyId(5), change }
}

#[tokio::test]
async fn an_agent_key_made_and_revoked_leaves_an_event_each_naming_the_key() {
    let db = TestDb::new().await;
    let mut owner = db.pool.acquire().await.expect("a connection");
    for change in [AgentKeyChange::Created, AgentKeyChange::Revoked] {
        record_agent_key_by_operator(&mut owner, &agent_key_event(change), &operator())
            .await
            .expect("record the event");
    }
    let events = event_rows(&mut owner).await;
    let keys: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT agent_key_id FROM security_events ORDER BY id")
            .fetch_all(&mut *owner)
            .await
            .expect("read the keys");
    drop(owner);
    db.drop_db().await;

    let by_operator = |event: &str| {
        let (program, os_user) = (Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()));
        (event.to_owned(), USER.0, None, program, os_user)
    };
    assert_eq!(events, [by_operator("agent_key_created"), by_operator("agent_key_revoked")]);
    assert_eq!(keys, [Some(5), Some(5)]);
}

#[tokio::test]
async fn an_entry_of_another_actor_is_not_written_as_the_operators() {
    let db = TestDb::new().await;
    let mut owner = db.pool.acquire().await.expect("a connection");
    let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
    let new = values(json!({"enabled": true}));
    let created = Event::Create(Record { name: "ana@example.com", values: &new });
    for actor in [Actor::User(USER), Actor::System("seeding")] {
        let entry = Entry {
            tenant: TenantId(TENANT),
            actor,
            agent: None,
            record_type: "user",
            record_id: USER.0,
            event: created,
        };
        let refused = record_by_operator(&mut owner, &schema, (&entry, &operator())).await;
        assert!(matches!(refused, Err(AuditLogError::InvalidSystemActor)), "{refused:?}");
    }
    drop(owner);
    assert_eq!(db.count("audit_log").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_role_cannot_write_an_operators_row() {
    let db = TestDb::new().await;
    let mut app = db.connect_as_app().await;
    let (operator, tenant) = (operator(), TenantId(TENANT));
    let tenant_row = record_tenant_created(&mut app, (tenant, "Forged"), &operator).await;
    let password_row = record_password_set_by_operator(&mut app, (tenant, USER), &operator).await;
    let event = agent_key_event(AgentKeyChange::Created);
    let agent_key_row = record_agent_key_by_operator(&mut app, &event, &operator).await;
    drop(app);
    let rows = (db.count("audit_log").await, db.count("security_events").await);
    db.drop_db().await;

    for refused in [tenant_row.map(|_| ()), password_row, agent_key_row] {
        let error = match refused {
            Err(AuditLogError::Database(error)) => error,
            other => panic!("expected a database refusal, got {other:?}"),
        };
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    }
    assert_eq!(rows, (0, 0));
}

#[tokio::test]
async fn a_row_whose_actor_does_not_fit_is_refused() {
    let db = TestDb::new().await;
    let statements = [
        // An account with no program: a user's row is never an operator's.
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, user_id, os_user, changes) \
         VALUES ($1, 'company', 1, 'create', 7, 'ana', '{}')",
        // An empty account, and one that would forge a second line.
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, system_actor, os_user, changes) \
         VALUES ($1, 'company', 1, 'create', 'erpcraft_admin', '', '{}')",
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, system_actor, os_user, changes) \
         VALUES ($1, 'company', 1, 'create', 'erpcraft_admin', E'ana\\nroot', '{}')",
        // The set-up program's name with no account: what the application role could write.
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, system_actor, changes) \
         VALUES ($1, 'company', 1, 'create', 'erpcraft_admin', '{}')",
        // No actor at all, and two.
        "INSERT INTO security_events (tenant_id, event, user_id) \
         VALUES ($1, 'password_reset', 7)",
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id, system_actor) \
         VALUES ($1, 'password_reset', 7, 3, 'erpcraft_admin')",
        // A change is the user's own: a program cannot have made it.
        "INSERT INTO security_events (tenant_id, event, user_id, system_actor, os_user) \
         VALUES ($1, 'password_changed', 7, 'erpcraft_admin', 'ana')",
        // An account next to a user, a program that is no snake case word, an empty account.
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id, os_user) \
         VALUES ($1, 'password_reset', 7, 3, 'ana')",
        "INSERT INTO security_events (tenant_id, event, user_id, system_actor) \
         VALUES ($1, 'password_reset', 7, 'Set Up')",
        "INSERT INTO security_events (tenant_id, event, user_id, system_actor, os_user) \
         VALUES ($1, 'password_reset', 7, 'erpcraft_admin', '')",
        // An agent key's event that names no key, one by a user, and a key on another event.
        "INSERT INTO security_events (tenant_id, event, user_id, system_actor, os_user) \
         VALUES ($1, 'agent_key_created', 7, 'erpcraft_admin', 'ana')",
        "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id, agent_key_id) \
         VALUES ($1, 'agent_key_revoked', 7, 3, 5)",
        "INSERT INTO security_events \
           (tenant_id, event, user_id, system_actor, os_user, agent_key_id) \
         VALUES ($1, 'password_reset', 7, 'erpcraft_admin', 'ana', 5)",
    ];
    for statement in statements {
        // The superuser holds every privilege: only the checks refuse.
        let error =
            sqlx::query(statement).bind(TENANT).execute(&db.pool).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    let rows = (db.count("audit_log").await, db.count("security_events").await);
    db.drop_db().await;
    assert_eq!(rows, (0, 0));
}

#[tokio::test]
async fn the_migration_runs_over_earlier_rows_and_leaves_them_as_they_were() {
    let (db, rest) = TestDb::migrated_over(BEFORE_OPERATOR_ACTOR, EARLIER_ROWS).await;
    let mut conn = db.pool.acquire().await.expect("a connection");
    let audit = audit_rows(&mut conn).await;
    let events = event_rows(&mut conn).await;
    drop(conn);
    db.drop_db().await;

    assert_eq!(rest, Ok(()), "the migration runs over existing rows");
    let actors: Vec<_> = audit.into_iter().map(|row| (row.0, row.1, row.2, row.4)).collect();
    assert_eq!(actors, [(None, Some("seeding".to_owned()), None, 101)]);
    let expected = [
        ("password_changed".to_owned(), 7, Some(7), None, None),
        ("password_reset".to_owned(), 7, Some(3), None, None),
    ];
    assert_eq!(events, expected);
}
