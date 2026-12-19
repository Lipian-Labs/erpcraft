// SPDX-License-Identifier: AGPL-3.0-only
//! What one user did, against the migrated database (#26): erpcraft-audit's `user_activity` run
//! through the application role. Users read their own rows and a System Manager another's, newest
//! first; a reader who may not read the user is refused as for a user who does not exist; rows of
//! records the reader may not read, and of records that are gone, are left out while pages stay
//! full; a cursor must be a row of the user asked about; and a scan stops at its bound with a
//! cursor that goes on after the rows it read. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use erpcraft_audit::{
    ActivityEntry, ActivityPage, ActivityRequest, Actor, AuditId, AuditLogError, Entry,
    MAX_SCANNED_ROWS, Page, StoredActor, record, user_activity,
};
use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_core::audit::{Event, FieldChange, Record, Values};
use erpcraft_meta::Schema;
use erpcraft_permissions::PermissionError;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use common::{COMPANY, OTHER_COMPANY, TENANT, TestDb};

/// An id no company of the tests has: a record that is gone.
const GONE_COMPANY: i64 = 999_999;

/// An id no user of the tests has.
const NO_USER: UserId = UserId(999_999);

fn schema() -> Schema {
    erpcraft_core::platform_schema().expect("the platform schema is accepted")
}

fn values(json: Value) -> Values {
    match json {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// Creates a user of `TENANT` with `email` and gives them `roles` (by name).
async fn add_user(conn: &mut PgConnection, (email, roles): (&str, &[&str])) -> Principal {
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
         VALUES ($1, $2, $2, 'Test User', 'Staff') RETURNING id",
    )
    .bind(TENANT)
    .bind(email)
    .fetch_one(&mut *conn)
    .await
    .expect("create the user");
    for (idx, role) in (1_i32..).zip(roles) {
        sqlx::query(
            "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
             SELECT $1, $2, $3, id FROM \"role\" WHERE tenant_id = $1 AND role_name = $4",
        )
        .bind(TENANT)
        .bind(user)
        .bind(idx)
        .bind(*role)
        .execute(&mut *conn)
        .await
        .expect("give the role");
    }
    Principal { tenant_id: TenantId(TENANT), user_id: UserId(user) }
}

/// Restricts `user` to company `company`, wherever companies appear.
async fn restrict_to_company(conn: &mut PgConnection, user: Principal, company: i64) {
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         VALUES ($1, md5(random()::text), $2, 'company', $3)",
    )
    .bind(TENANT)
    .bind(user.user_id.0)
    .bind(company)
    .execute(conn)
    .await
    .expect("add the user permission");
}

/// Writes, as `actor`, a change of company `company`'s tax id to `tax_id`, committed; returns the
/// row's id.
async fn change_company(
    conn: &mut PgConnection,
    actor: Principal,
    (company, tax_id): (i64, &str),
) -> AuditId {
    let old = values(json!({"tax_id": null}));
    let new = values(json!({"tax_id": tax_id}));
    let event = Event::Change {
        old: Record { name: "Some Co", values: &old },
        new: Record { name: "Some Co", values: &new },
    };
    write(conn, (actor, ("company", company), event)).await
}

/// Writes, as `actor`, a change of the Tenant Settings' time zone, committed; returns the row's id.
async fn change_settings(conn: &mut PgConnection, actor: Principal) -> AuditId {
    let old = values(json!({"time_zone": "UTC"}));
    let new = values(json!({"time_zone": "Europe/Madrid"}));
    let event = Event::Change {
        old: Record { name: "", values: &old },
        new: Record { name: "", values: &new },
    };
    write(conn, (actor, ("tenant_settings", TENANT), event)).await
}

/// Writes `event` on the record `(record_type, record_id)` as `actor`, in a transaction of its
/// own; returns the row's id.
async fn write(
    conn: &mut PgConnection,
    (actor, (record_type, record_id), event): (Principal, (&str, i64), Event<'_>),
) -> AuditId {
    let entry = Entry {
        tenant: TenantId(TENANT),
        actor: Actor::User(actor.user_id),
        agent: None,
        record_type,
        record_id,
        event,
    };
    let mut tx = conn.begin().await.expect("begin");
    let id = record(&mut tx, &schema(), &entry).await.expect("write the audit row").expect("a row");
    tx.commit().await.expect("commit");
    id
}

/// One page of `user`'s activity for `principal`.
async fn activity(
    conn: &mut PgConnection,
    (principal, user): (Principal, UserId),
    page: Page,
) -> Result<ActivityPage, AuditLogError> {
    user_activity(conn, &schema(), &ActivityRequest { principal, user, page }).await
}

/// Each row's id and record, newest first.
fn rows(page: &ActivityPage) -> Vec<(AuditId, (String, i64))> {
    let id_and_record =
        |row: &ActivityEntry| (row.entry.id, (row.record_type.clone(), row.record_id));
    page.entries.iter().map(id_and_record).collect()
}

fn company(id: i64) -> (String, i64) {
    ("company".to_owned(), id)
}

/// The fields a change of one field from `old` to `new` records.
fn changed(field: &str, (old, new): (Value, Value)) -> Vec<FieldChange> {
    vec![FieldChange::Value { field: field.to_owned(), old, new }]
}

/// The fields `change_company` records for `tax_id`.
fn tax_id_set(tax_id: &str) -> Vec<FieldChange> {
    changed("tax_id", (Value::Null, json!(tax_id)))
}

#[tokio::test]
async fn users_read_their_own_activity_and_a_system_manager_anothers() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let worker = add_user(&mut conn, ("worker@example.com", &["Accounts User"])).await;
    let admin = add_user(&mut conn, ("admin@example.com", &["System Manager"])).await;
    let reader = add_user(&mut conn, ("reader@example.com", &["Accounts User"])).await;
    let t1 = change_company(&mut conn, worker, (COMPANY, "T-1")).await;
    let t2 = change_company(&mut conn, worker, (OTHER_COMPANY, "T-2")).await;
    let zone = change_settings(&mut conn, worker).await;
    let t3 = change_company(&mut conn, worker, (COMPANY, "T-3")).await;
    // Another user's row is never in the worker's activity.
    change_company(&mut conn, admin, (COMPANY, "T-4")).await;
    let settings = ("tenant_settings".to_owned(), TENANT);
    let expected = vec![
        (t3, company(COMPANY)),
        (zone, settings),
        (t2, company(OTHER_COMPANY)),
        (t1, company(COMPANY)),
    ];
    let zone_set = changed("time_zone", (json!("UTC"), json!("Europe/Madrid")));
    let expected_fields = vec![tax_id_set("T-3"), zone_set, tax_id_set("T-2"), tax_id_set("T-1")];

    let own = activity(&mut conn, (worker, worker.user_id), Page::default()).await.unwrap();
    assert_eq!(rows(&own), expected);
    assert_eq!(own.next, None);
    let fields: Vec<Vec<FieldChange>> =
        own.entries.iter().map(|row| row.entry.changes.fields.clone()).collect();
    assert_eq!(fields, expected_fields);
    let by_worker = StoredActor::User(worker.user_id);
    assert!(own.entries.iter().all(|row| row.entry.actor == by_worker), "{own:?}");
    let by_admin = activity(&mut conn, (admin, worker.user_id), Page::default()).await.unwrap();
    assert_eq!(by_admin, own);

    let refused = activity(&mut conn, (reader, worker.user_id), Page::default()).await;
    assert!(
        matches!(refused, Err(AuditLogError::Permission(PermissionError::Refused(_)))),
        "{refused:?}"
    );
    let nobody = activity(&mut conn, (admin, NO_USER), Page::default()).await;
    assert!(
        matches!(nobody, Err(AuditLogError::Permission(PermissionError::NotFound))),
        "{nobody:?}"
    );
    let empty_page = activity(&mut conn, (worker, worker.user_id), Page { before: None, limit: 0 });
    assert!(matches!(empty_page.await, Err(AuditLogError::InvalidLimit)));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_user_who_no_longer_exists_reads_as_missing_even_asking_for_themself() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    // A session that outlived its user: the principal names a user the tenant does not have.
    let gone = Principal { tenant_id: TenantId(TENANT), user_id: NO_USER };
    let own = activity(&mut conn, (gone, NO_USER), Page::default()).await;
    assert!(matches!(own, Err(AuditLogError::Permission(PermissionError::NotFound))), "{own:?}");
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_cursor_must_be_a_row_of_the_user_asked_about() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let worker = add_user(&mut conn, ("worker@example.com", &["Accounts User"])).await;
    let admin = add_user(&mut conn, ("admin@example.com", &["System Manager"])).await;
    let reader = add_user(&mut conn, ("reader@example.com", &["Accounts User"])).await;
    let first = change_company(&mut conn, worker, (COMPANY, "T-1")).await;
    let second = change_company(&mut conn, worker, (COMPANY, "T-2")).await;
    let admins = change_company(&mut conn, admin, (COMPANY, "T-3")).await;
    let after = |row: AuditId| Page { before: Some(row), ..Page::default() };

    let rest = activity(&mut conn, (worker, worker.user_id), after(second)).await.unwrap();
    assert_eq!((rows(&rest), rest.next), (vec![(first, company(COMPANY))], None));
    let unknown = AuditId(i64::MAX);
    for (principal, cursor) in [(worker, admins), (admin, admins), (worker, unknown)] {
        let refused = activity(&mut conn, (principal, worker.user_id), after(cursor)).await;
        assert!(matches!(refused, Err(AuditLogError::InvalidCursor)), "{refused:?}");
    }
    // A reader who may not see the user learns nothing of the cursor: the refusal comes first.
    let refused = activity(&mut conn, (reader, worker.user_id), after(admins)).await;
    assert!(
        matches!(refused, Err(AuditLogError::Permission(PermissionError::Refused(_)))),
        "{refused:?}"
    );
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn rows_the_reader_may_not_read_are_left_out_and_pages_stay_full() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let worker = add_user(&mut conn, ("worker@example.com", &["Accounts User"])).await;
    let admin = add_user(&mut conn, ("admin@example.com", &["System Manager"])).await;
    let held = add_user(&mut conn, ("held@example.com", &["System Manager"])).await;
    restrict_to_company(&mut conn, held, OTHER_COMPANY).await;
    let mut written = Vec::new();
    for (company, tax_id) in [
        (OTHER_COMPANY, "O-1"),
        (COMPANY, "C-1"),
        (OTHER_COMPANY, "O-2"),
        (COMPANY, "C-2"),
        (GONE_COMPANY, "G-1"),
        (OTHER_COMPANY, "O-3"),
    ] {
        written.push(change_company(&mut conn, worker, (company, tax_id)).await);
    }
    let [o1, c1, o2, c2, _gone, o3] = <[AuditId; 6]>::try_from(written).unwrap();
    let other = |id: AuditId| (id, company(OTHER_COMPANY));

    // Held to Other Co: two full pages hold its three rows, past the rows left out between.
    let first = Page { before: None, limit: 2 };
    let page = activity(&mut conn, (held, worker.user_id), first).await.unwrap();
    assert_eq!((rows(&page), page.next), (vec![other(o3), other(o2)], Some(o2)));
    let last_shown = page.entries.last().map(|row| row.entry.id);
    assert_eq!(page.next, last_shown);
    let second = Page { before: page.next, limit: 2 };
    let rest = activity(&mut conn, (held, worker.user_id), second).await.unwrap();
    assert_eq!((rows(&rest), rest.next), (vec![other(o1)], None));

    // Unrestricted, every row of a record that exists; the gone company's row is left out.
    let all = activity(&mut conn, (admin, worker.user_id), Page::default()).await.unwrap();
    let own = |id: AuditId| (id, company(COMPANY));
    assert_eq!(rows(&all), [other(o3), own(c2), other(o2), own(c1), other(o1)]);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_scan_stops_at_its_bound_and_goes_on_from_the_last_row_read() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let worker = add_user(&mut conn, ("worker@example.com", &["Accounts User"])).await;
    let held = add_user(&mut conn, ("held@example.com", &["System Manager"])).await;
    restrict_to_company(&mut conn, held, OTHER_COMPANY).await;
    let shown = change_company(&mut conn, worker, (OTHER_COMPANY, "O-1")).await;
    // More rows than one request reads, all of a company `held` may not read, written after it.
    let hidden_rows = i64::try_from(MAX_SCANNED_ROWS).unwrap().saturating_add(1);
    let mut hidden: Vec<i64> = sqlx::query_scalar(
        "INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
         SELECT $1, 'company', $2, 'change', $3, '{\"fields\": [], \"rows\": []}' \
           FROM generate_series(1, $4) \
         RETURNING id",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(worker.user_id.0)
    .bind(hidden_rows)
    .fetch_all(&mut conn)
    .await
    .expect("write the hidden rows");
    hidden.sort_unstable_by(|a, b| b.cmp(a));
    // The bound's worth of rows, newest first: the cursor is the oldest of them.
    let last_scanned = AuditId(hidden[MAX_SCANNED_ROWS.saturating_sub(1)]);

    let page = activity(&mut conn, (held, worker.user_id), Page::default()).await.unwrap();
    assert!(page.entries.is_empty(), "{page:?}");
    assert_eq!(page.next, Some(last_scanned), "the scan stopped at its bound, with rows left");
    let rest = Page { before: page.next, ..Page::default() };
    let rest = activity(&mut conn, (held, worker.user_id), rest).await.unwrap();
    assert_eq!((rows(&rest), rest.next), (vec![(shown, company(OTHER_COMPANY))], None));
    drop(conn);
    db.drop_db().await;
}
