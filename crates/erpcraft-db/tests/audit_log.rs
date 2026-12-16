// SPDX-License-Identifier: AGPL-3.0-only
//! The audit log against the migrated database (#62): erpcraft-audit's `record` and `history`
//! run through the application role. Each operation leaves exactly one row with the right
//! columns, a rollback leaves none, the table is insert-only by grant and by trigger, sensitive
//! fields and personal values never reach it, a history is read only by a user who may read the
//! record, never across tenants, and a link value its reader's user permissions refuse, or a name
//! whose record now was created after the row, is hidden in its row, never dropped with it.
//! Built only with `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-audit, because they need this crate's migrated test
//! databases (`common`), as `roles_permissions.rs` does for erpcraft-permissions.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{
    Actor, AuditId, AuditLogError, Entry, HistoryEntry, HistoryRequest, Page, StoredActor, history,
    record,
};
use erpcraft_auth::{AgentKeyId, Principal, TenantId, UserId};
use erpcraft_core::audit::{Event, Operation, Record, Values};
use erpcraft_core::permissions::Refusal;
use erpcraft_meta::Schema;
use erpcraft_permissions::PermissionError;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection, Row};

use common::{
    CHECK_VIOLATION, COMPANY, INSUFFICIENT_PRIVILEGE, OTHER_COMPANY, RESTRICT_VIOLATION, SYNC_IDS,
    TENANT, TestDb, country_row, sqlstate, usd_row,
};

/// A second tenant, made by the test that needs one.
const OTHER_TENANT: i64 = 2;

fn schema() -> Schema {
    erpcraft_core::platform_schema().expect("the platform schema is accepted")
}

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// The seeded company as the tests' events see it before and after their one change: its
/// abbreviation goes from `TC` to `TCO`.
fn company_values() -> (Values, Values) {
    let before = json!({"company_name": "Test Co", "abbr": "TC", "country": "US"});
    let after = json!({"company_name": "Test Co", "abbr": "TCO", "country": "US"});
    (values(before), values(after))
}

/// `old` and `new` as the records of a company named "Test Co".
fn named_test_co<'v>(old: &'v Values, new: &'v Values) -> (Record<'v>, Record<'v>) {
    (Record { name: "Test Co", values: old }, Record { name: "Test Co", values: new })
}

/// An entry for `TENANT`'s `COMPANY`.
fn company_entry(actor: Actor, event: Event<'_>) -> Entry<'_> {
    Entry {
        tenant: TenantId(TENANT),
        actor,
        agent: None,
        record_type: "company",
        record_id: COMPANY,
        event,
    }
}

/// Writes `entry` in a transaction of its own and commits it.
async fn record_committed(
    conn: &mut PgConnection,
    schema: &Schema,
    entry: &Entry<'_>,
) -> Option<AuditId> {
    let mut tx = conn.begin().await.expect("begin");
    let id = record(&mut tx, schema, entry).await.expect("write the audit row");
    tx.commit().await.expect("commit");
    id
}

/// An audit row as `(record_type, record_id, record_name, operation, user_id, system_actor,
/// changes, recorded_at set by now)`.
type StoredRow = (String, i64, Option<String>, String, Option<i64>, Option<String>, Value, bool);

/// Every audit row of `tenant`, oldest first.
async fn stored_rows(conn: &mut PgConnection, tenant: i64) -> Vec<StoredRow> {
    let rows = sqlx::query(
        "SELECT record_type::text, record_id, record_name::text, operation::text, user_id, \
                system_actor::text, changes::text, recorded_at <= now() \
           FROM audit_log WHERE tenant_id = $1 ORDER BY id",
    )
    .bind(tenant)
    .fetch_all(conn)
    .await
    .expect("read the audit rows");
    rows.iter()
        .map(|row| {
            let changes: String = row.get(6);
            let changes: Value = serde_json::from_str(&changes).expect("the changes are JSON");
            (
                row.get(0),
                row.get(1),
                row.get(2),
                row.get(3),
                row.get(4),
                row.get(5),
                changes,
                row.get(7),
            )
        })
        .collect()
}

/// Creates a user of `tenant` with `email` and gives them `roles` (by name).
async fn add_user(
    conn: &mut PgConnection,
    tenant: i64,
    (email, roles): (&str, &[&str]),
) -> Principal {
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
         VALUES ($1, $2, $2, 'Test User', 'Staff') RETURNING id",
    )
    .bind(tenant)
    .bind(email)
    .fetch_one(&mut *conn)
    .await
    .expect("create the user");
    for (idx, role) in (1_i32..).zip(roles) {
        sqlx::query(
            "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
             SELECT $1, $2, $3, id FROM \"role\" WHERE tenant_id = $1 AND role_name = $4",
        )
        .bind(tenant)
        .bind(user)
        .bind(idx)
        .bind(*role)
        .execute(&mut *conn)
        .await
        .expect("give the role");
    }
    Principal { tenant_id: TenantId(tenant), user_id: UserId(user) }
}

#[tokio::test]
async fn each_operation_leaves_exactly_one_row_with_the_right_columns() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = schema();
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &[])).await;
    let (old, new) = company_values();
    let (was, is) = named_test_co(&old, &new);
    let abbr = json!({"kind": "value", "field": "abbr", "old": "TC", "new": "TCO"});
    let cases = [
        (
            Event::Create(is),
            json!([
                {"kind": "value", "field": "company_name", "old": null, "new": "Test Co"},
                {"kind": "value", "field": "abbr", "old": null, "new": "TCO"},
                {"kind": "value", "field": "country", "old": null, "new": "US"},
                {"kind": "value", "field": "name", "old": null, "new": "Test Co"},
            ]),
        ),
        (Event::Change { old: was, new: is }, json!([abbr.clone()])),
        (
            Event::Delete(was),
            json!([
                {"kind": "value", "field": "company_name", "old": "Test Co", "new": null},
                {"kind": "value", "field": "abbr", "old": "TC", "new": null},
                {"kind": "value", "field": "country", "old": "US", "new": null},
                {"kind": "value", "field": "name", "old": "Test Co", "new": null},
            ]),
        ),
        (Event::Submit { old: was, new: is }, json!([abbr.clone()])),
        (Event::Cancel { old: was, new: is }, json!([abbr])),
    ];
    for (written, (event, fields)) in (1_usize..).zip(cases) {
        let entry = company_entry(Actor::User(user.user_id), event);
        assert!(record_committed(&mut conn, &schema, &entry).await.is_some());
        let rows = stored_rows(&mut conn, TENANT).await;
        assert_eq!(rows.len(), written, "{:?}", event.operation());
        let expected = (
            "company".to_owned(),
            COMPANY,
            Some("Test Co".to_owned()),
            event.operation().as_str().to_owned(),
            Some(user.user_id.0),
            None,
            json!({"fields": fields, "rows": []}),
            true,
        );
        assert_eq!(rows.last(), Some(&expected));
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_change_that_changes_nothing_and_a_rollback_leave_no_row() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = schema();
    let (old, new) = company_values();
    let same = Record { name: "Test Co", values: &old };
    let unchanged = company_entry(Actor::System("seeding"), Event::Change { old: same, new: same });
    assert_eq!(record_committed(&mut conn, &schema, &unchanged).await, None);

    let is = Record { name: "Test Co", values: &new };
    let changed = company_entry(Actor::System("seeding"), Event::Change { old: same, new: is });
    let mut tx = conn.begin().await.expect("begin");
    let id = record(&mut tx, &schema, &changed).await.expect("write the audit row");
    assert!(id.is_some());
    tx.rollback().await.expect("roll back");
    assert_eq!(stored_rows(&mut conn, TENANT).await, []);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_system_action_is_stored_by_its_name_and_a_bad_name_is_refused() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = schema();
    let (_, new) = company_values();
    let event = Event::Create(Record { name: "Test Co", values: &new });
    record_committed(&mut conn, &schema, &company_entry(Actor::System("seeding"), event)).await;
    let rows = stored_rows(&mut conn, TENANT).await;
    let actors: Vec<(Option<i64>, Option<String>)> =
        rows.into_iter().map(|row| (row.4, row.5)).collect();
    assert_eq!(actors, [(None, Some("seeding".to_owned()))]);
    let bad = company_entry(Actor::System("Bad Actor"), event);
    let refused = record(&mut conn, &schema, &bad).await;
    assert!(matches!(refused, Err(AuditLogError::InvalidSystemActor)), "{refused:?}");
    assert_eq!(db.count("audit_log").await, 1);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_role_may_only_read_and_append_and_the_trigger_refuses_everyone() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let (_, new) = company_values();
    let event = Event::Create(Record { name: "Test Co", values: &new });
    record_committed(&mut conn, &schema(), &company_entry(Actor::System("seeding"), event)).await;
    let changes = [
        "UPDATE audit_log SET record_name = 'Forged' WHERE tenant_id = $1",
        "DELETE FROM audit_log WHERE tenant_id = $1",
        // Sets the time, which only the database may.
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, system_actor, changes, recorded_at) \
         VALUES ($1, 'company', 1, 'create', 'seeding', '{}', now() - interval '1 day')",
    ];
    for statement in changes {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    let error = sqlx::query("TRUNCATE audit_log").execute(&mut conn).await.expect_err("truncate");
    assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    // The superuser holds every privilege; the trigger still refuses, even a change of no row.
    for statement in [
        "UPDATE audit_log SET record_name = 'Forged' WHERE tenant_id = $1",
        "DELETE FROM audit_log WHERE tenant_id = $1",
        "DELETE FROM audit_log WHERE tenant_id = $1 AND false",
    ] {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&db.pool).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(RESTRICT_VIOLATION), "{statement}");
    }
    let error = sqlx::query("TRUNCATE audit_log").execute(&db.pool).await.expect_err("truncate");
    assert_eq!(sqlstate(&error).as_deref(), Some(RESTRICT_VIOLATION));
    assert_eq!(db.count("audit_log").await, 1);
    drop(conn);
    db.drop_db().await;
}

/// The platform schema with the company's `abbr` marked sensitive, for the test of secrets (no
/// platform field is one yet).
fn schema_with_secret_abbr() -> Schema {
    let mut record_types = schema().record_types().to_vec();
    record_types
        .iter_mut()
        .filter(|record_type| record_type.name == "company")
        .flat_map(|record_type| record_type.sections.iter_mut())
        .flat_map(|section| section.fields.iter_mut())
        .filter(|field| field.name == "abbr")
        .for_each(|field| field.sensitive = true);
    Schema::new(record_types).expect("the changed schema is accepted")
}

/// Every `changes` of the audit log, as text.
async fn all_changes(conn: &mut PgConnection) -> String {
    let changes: Vec<String> = sqlx::query_scalar("SELECT changes::text FROM audit_log")
        .fetch_all(conn)
        .await
        .expect("read the changes");
    changes.concat()
}

#[tokio::test]
async fn a_sensitive_field_never_reaches_the_table() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = schema_with_secret_abbr();
    let (old, new) = company_values();
    let (was, is) = named_test_co(&old, &new);
    for event in [Event::Create(is), Event::Change { old: was, new: is }, Event::Delete(was)] {
        record_committed(&mut conn, &schema, &company_entry(Actor::System("seeding"), event)).await;
    }
    // The change touched only the secret, so it wrote no row: the create and the delete did.
    assert_eq!(db.count("audit_log").await, 2);
    let text = all_changes(&mut conn).await;
    for secret in ["abbr", "\"TC\"", "TCO"] {
        assert!(!text.contains(secret), "{secret} reached the audit log: {text}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_users_email_and_name_never_reach_the_table() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let schema = schema();
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &[])).await;
    let old = values(json!({"email": "ana@example.com", "full_name": "Ana Ruiz"}));
    let new = values(json!({"email": "ana.r@example.com", "full_name": "Ana Ruiz-Lee"}));
    let event = Event::Change {
        old: Record { name: "ana@example.com", values: &old },
        new: Record { name: "ana.r@example.com", values: &new },
    };
    let entry = Entry {
        tenant: TenantId(TENANT),
        actor: Actor::User(user.user_id),
        agent: None,
        record_type: "user",
        record_id: user.user_id.0,
        event,
    };
    record_committed(&mut conn, &schema, &entry).await;
    let rows = stored_rows(&mut conn, TENANT).await;
    let expected = json!({"fields": [
        {"kind": "personal", "field": "email"},
        {"kind": "personal", "field": "full_name"},
        {"kind": "personal", "field": "name"},
    ], "rows": []});
    let stored: Vec<(Option<String>, Value)> = rows.into_iter().map(|row| (row.2, row.6)).collect();
    assert_eq!(stored, [(None, expected)]);
    let text = all_changes(&mut conn).await;
    for value in ["ana", "example", "Ruiz"] {
        assert!(!text.contains(value), "{value} reached the audit log: {text}");
    }
    drop(conn);
    db.drop_db().await;
}

/// Restricts `user` to company `company` of `TENANT`, wherever companies appear.
async fn restrict_to_company(conn: &mut PgConnection, user: Principal, company: i64) {
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         VALUES ($1, md5(random()::text), $2, 'company', $3)",
    )
    .bind(user.tenant_id.0)
    .bind(user.user_id.0)
    .bind(company)
    .execute(conn)
    .await
    .expect("add the user permission");
}

/// The company `COMPANY`'s history for `principal`, one page.
async fn company_history(
    conn: &mut PgConnection,
    principal: Principal,
    page: Page,
) -> Result<Vec<HistoryEntry>, AuditLogError> {
    let request = HistoryRequest { principal, record_type: "company", record_id: COMPANY, page };
    history(conn, &schema(), &request).await
}

fn operations(entries: &[HistoryEntry]) -> Vec<Operation> {
    entries.iter().map(|entry| entry.operation).collect()
}

#[tokio::test]
async fn a_history_is_read_newest_first_only_by_users_who_may_read_the_record() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let nobody = add_user(&mut conn, TENANT, ("nobody@example.com", &[])).await;
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts User"])).await;
    restrict_to_company(&mut conn, held, OTHER_COMPANY).await;
    let (old, new) = company_values();
    let (was, is) = named_test_co(&old, &new);
    let change = Event::Change { old: was, new: is };
    for event in [Event::Create(was), change, Event::Submit { old: is, new: is }] {
        let entry = company_entry(Actor::User(reader.user_id), event);
        record_committed(&mut conn, &schema(), &entry).await;
    }

    let all = company_history(&mut conn, reader, Page::default()).await.expect("the reader's");
    assert_eq!(operations(&all), [Operation::Submit, Operation::Change, Operation::Create]);
    assert!(all.iter().all(|entry| entry.actor == StoredActor::User(reader.user_id)));
    assert!(all.iter().all(|entry| entry.record_name.as_deref() == Some("Test Co")));
    let first = company_history(&mut conn, reader, Page { before: None, limit: 1 }).await.unwrap();
    assert_eq!(operations(&first), [Operation::Submit]);
    let rest = Page { before: Some(first[0].id), limit: 2 };
    let next = company_history(&mut conn, reader, rest).await.unwrap();
    assert_eq!(operations(&next), [Operation::Change, Operation::Create]);

    let refused = company_history(&mut conn, nobody, Page::default()).await;
    assert!(
        matches!(
            refused,
            Err(AuditLogError::Permission(PermissionError::Refused(Refusal::NoRule)))
        ),
        "{refused:?}"
    );
    let restricted = company_history(&mut conn, held, Page::default()).await;
    assert!(
        matches!(
            restricted,
            Err(AuditLogError::Permission(PermissionError::Refused(Refusal::RestrictedRecord)))
        ),
        "{restricted:?}"
    );
    let empty_page = company_history(&mut conn, reader, Page { before: None, limit: 0 }).await;
    assert!(matches!(empty_page, Err(AuditLogError::InvalidLimit)), "{empty_page:?}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn another_tenants_rows_are_never_returned() {
    let db = TestDb::new().await;
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({OTHER_TENANT}, 'Other'); \
         {SYNC_IDS}"
    )))
    .execute(&db.pool)
    .await
    .expect("create the other tenant");
    let mut conn = db.connect_as_app().await;
    let schema = schema();
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let (_, new) = company_values();
    let event = Event::Create(Record { name: "Test Co", values: &new });
    record_committed(&mut conn, &schema, &company_entry(Actor::User(reader.user_id), event)).await;
    // The other tenant's row names the same record type and record id.
    let seeding = company_entry(Actor::System("seeding"), event);
    let elsewhere = Entry { tenant: TenantId(OTHER_TENANT), ..seeding };
    // Written as the server writes it: on a connection acting for that tenant.
    let mut there = db.connect_as_app_for(OTHER_TENANT).await;
    record_committed(&mut there, &schema, &elsewhere).await;

    let mine = company_history(&mut conn, reader, Page::default()).await.expect("the reader's");
    let actors: Vec<StoredActor> = mine.into_iter().map(|entry| entry.actor).collect();
    assert_eq!(actors, [StoredActor::User(reader.user_id)]);
    // Asked as the other tenant, the user is unknown there and the record is not there.
    let outside = Principal { tenant_id: TenantId(OTHER_TENANT), ..reader };
    let refused = company_history(&mut there, outside, Page::default()).await;
    assert!(
        matches!(
            refused,
            Err(AuditLogError::Permission(PermissionError::NotFound | PermissionError::Refused(_)))
        ),
        "{refused:?}"
    );
    drop(there);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_change_through_an_agent_key_names_the_key_next_to_the_user() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    let (_, new) = company_values();
    let event = Event::Create(Record { name: "Test Co", values: &new });
    let by_hand = company_entry(Actor::User(reader.user_id), event);
    let by_agent = Entry { agent: Some(AgentKeyId(5)), ..by_hand };
    for entry in [&by_hand, &by_agent] {
        record_committed(&mut conn, &schema(), entry).await;
    }
    let rows = company_history(&mut conn, reader, Page::default()).await.expect("the reader's");
    let shown: Vec<_> = rows.into_iter().map(|row| (row.actor, row.agent)).collect();
    let actor = StoredActor::User(reader.user_id);
    assert_eq!(shown, [(actor.clone(), Some(AgentKeyId(5))), (actor, None)]);

    // Without a user, erpcraft-audit refuses the entry and the table the row.
    let system = Entry { actor: Actor::System("seeding"), ..by_agent };
    let refused = record(&mut conn, &schema(), &system).await;
    assert!(matches!(refused, Err(AuditLogError::AgentWithoutUser)), "{refused:?}");
    let error = sqlx::query(
        "INSERT INTO audit_log \
           (tenant_id, record_type, record_id, operation, system_actor, changes, agent_key_id) \
         VALUES ($1, 'company', 1, 'create', 'seeding', '{}', 5)",
    )
    .bind(TENANT)
    .execute(&mut conn)
    .await
    .expect_err("an agent key with no user");
    assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION));
    drop(conn);
    db.drop_db().await;
}

/// Creates the company `name`, abbreviated `abbr`, of `TENANT`, as the superuser; its id.
async fn add_company(db: &TestDb, (name, abbr): (&str, &str)) -> i64 {
    let usd = usd_row(&db.pool, TENANT).await;
    let us = country_row(&db.pool, TENANT, "US").await;
    sqlx::query_scalar(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         VALUES ($1, $2, $2, $3, $4, $5) RETURNING id",
    )
    .bind(TENANT)
    .bind(name)
    .bind(abbr)
    .bind(us)
    .bind(usd)
    .fetch_one(&db.pool)
    .await
    .expect("create the company")
}

/// One row's changes and hidden fields, as JSON and names.
fn shown(entries: &[HistoryEntry]) -> (Value, Vec<String>) {
    let [entry] = entries else { panic!("one row: {entries:?}") };
    let changes = serde_json::to_value(&entry.changes).expect("changes as JSON");
    (changes, entry.hidden.clone())
}

#[tokio::test]
async fn a_link_value_the_reader_may_not_see_is_hidden_and_its_row_kept() {
    let db = TestDb::new().await;
    let third = add_company(&db, ("Third Co", "THC")).await;
    let mut conn = db.connect_as_app().await;
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts User"])).await;
    restrict_to_company(&mut conn, held, COMPANY).await;
    restrict_to_company(&mut conn, held, third).await;
    let free = add_user(&mut conn, TENANT, ("free@example.com", &["Accounts User"])).await;
    // COMPANY's parent moves from Other Co, which `held` may not reach, to Third Co, which they
    // may; its tax id, not a link, changes with it.
    let old = values(json!({"parent_company": "Other Co", "tax_id": "T-1"}));
    let new = values(json!({"parent_company": "Third Co", "tax_id": "T-2"}));
    let (was, is) = named_test_co(&old, &new);
    let change = company_entry(Actor::System("seeding"), Event::Change { old: was, new: is });
    record_committed(&mut conn, &schema(), &change).await;
    let tax_id = json!({"kind": "value", "field": "tax_id", "old": "T-1", "new": "T-2"});

    let for_held = company_history(&mut conn, held, Page::default()).await.expect("held's");
    let parent =
        json!({"kind": "value", "field": "parent_company", "old": null, "new": "Third Co"});
    let hidden = json!({"fields": [parent, tax_id.clone()], "rows": []});
    assert_eq!(shown(&for_held), (hidden, vec!["parent_company".to_owned()]));

    let for_free = company_history(&mut conn, free, Page::default()).await.expect("free's");
    let parent =
        json!({"kind": "value", "field": "parent_company", "old": "Other Co", "new": "Third Co"});
    let whole = json!({"fields": [parent, tax_id], "rows": []});
    assert_eq!(shown(&for_free), (whole, Vec::new()));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_name_whose_record_now_was_created_after_the_row_is_hidden() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts User"])).await;
    restrict_to_company(&mut conn, held, COMPANY).await;
    // The row names a parent no record has yet; a company the reader may reach takes the name
    // afterwards, so it cannot be the company the row meant.
    let old = values(json!({"parent_company": "Later Co"}));
    let new = values(json!({"parent_company": null}));
    let (was, is) = named_test_co(&old, &new);
    let change = company_entry(Actor::System("seeding"), Event::Change { old: was, new: is });
    record_committed(&mut conn, &schema(), &change).await;
    let later = add_company(&db, ("Later Co", "LAC")).await;
    restrict_to_company(&mut conn, held, later).await;

    let for_held = company_history(&mut conn, held, Page::default()).await.expect("held's");
    let parent = json!({"kind": "value", "field": "parent_company", "old": null, "new": null});
    let hidden = json!({"fields": [parent], "rows": []});
    assert_eq!(shown(&for_held), (hidden, vec!["parent_company".to_owned()]));
    drop(conn);
    db.drop_db().await;
}
