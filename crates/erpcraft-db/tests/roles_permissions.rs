// SPDX-License-Identifier: AGPL-3.0-only
//! Roles and permissions against the migrated database (#61): the standard roles and default
//! rules every tenant gets, roles per tenant, the checks on stored rules and user permissions,
//! erpcraft-permissions' decision and list filter run through the application role, and the
//! application role's grants. Built only with `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-permissions, because they need this crate's migrated test
//! databases (`common`), as `users_sign_in.rs` does for erpcraft-auth.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::collections::BTreeSet;

use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_core::permissions::Refusal;
use erpcraft_meta::{PermissionType, Schema, default_permissions, default_roles};
use erpcraft_permissions::{PermissionError, RecordKey, Request, Subject, authorize, list_filter};
use sqlx::{AssertSqlSafe, PgConnection, Row};

use common::{
    CHECK_VIOLATION, COMPANY, INSUFFICIENT_PRIVILEGE, OTHER_COMPANY, SYNC_IDS, TENANT, TestDb,
    UNIQUE_VIOLATION, sqlstate,
};

/// The last migration before this one: rows made after it stand for an existing database.
const BEFORE_ROLES: i64 = 20_261_213_100_000;
/// A second tenant, made by the tests that need one.
const OTHER_TENANT: i64 = 2;
/// The tenant made before the migration in the seeding test.
const EXISTING_TENANT: i64 = 5;

fn schema() -> Schema {
    erpcraft_core::platform_schema().expect("the platform schema is accepted")
}

/// A rule as `(record type, role, if_owner, the names of the permissions it grants)`.
type RuleFacts = (String, String, bool, Vec<String>);

/// The stored rules of `tenant`.
async fn stored_rules(conn: &mut PgConnection, tenant: i64) -> BTreeSet<RuleFacts> {
    let rows = sqlx::query(
        "SELECT p.record_type, r.name, p.if_owner, \
                array_remove(ARRAY[ \
                    CASE WHEN p.\"read\" THEN 'read' END, CASE WHEN p.\"write\" THEN 'write' END, \
                    CASE WHEN p.\"create\" THEN 'create' END, \
                    CASE WHEN p.\"delete\" THEN 'delete' END, \
                    CASE WHEN p.\"submit\" THEN 'submit' END, \
                    CASE WHEN p.\"cancel\" THEN 'cancel' END, \
                    CASE WHEN p.\"amend\" THEN 'amend' END, \
                    CASE WHEN p.\"report\" THEN 'report' END, \
                    CASE WHEN p.\"export\" THEN 'export' END], NULL) \
           FROM permission_rule AS p \
           JOIN \"role\" AS r ON r.tenant_id = p.tenant_id AND r.id = p.\"role\" \
          WHERE p.tenant_id = $1",
    )
    .bind(tenant)
    .fetch_all(conn)
    .await
    .expect("read the stored rules");
    rows.iter().map(|row| (row.get(0), row.get(1), row.get(2), row.get(3))).collect()
}

/// The default rules of the platform schema, in the shape of [`stored_rules`].
fn expected_rules() -> BTreeSet<RuleFacts> {
    default_permissions(&schema())
        .into_iter()
        .map(|default| {
            let names = default.rule.permissions.iter().map(|kind| kind.as_str().to_owned());
            (default.record_type, default.rule.role, default.rule.if_owner, names.collect())
        })
        .collect()
}

/// The role names of `tenant`, sorted.
async fn role_names(conn: &mut PgConnection, tenant: i64) -> Vec<String> {
    sqlx::query_scalar("SELECT role_name::text FROM \"role\" WHERE tenant_id = $1 ORDER BY 1")
        .bind(tenant)
        .fetch_all(conn)
        .await
        .expect("read the roles")
}

/// The roles every tenant gets: the standard ones and those the default rules name.
fn expected_roles() -> Vec<String> {
    let mut roles: BTreeSet<String> = default_roles(&schema()).into_iter().collect();
    roles.extend(["System Manager", "All"].map(str::to_owned));
    roles.into_iter().collect()
}

/// Sorts names the way Postgres's `ORDER BY` may not (collations differ): byte order.
fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

#[tokio::test]
async fn every_new_tenant_gets_the_standard_roles_and_the_default_rules() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    assert_eq!(sorted(role_names(&mut conn, TENANT).await), expected_roles());
    assert_eq!(stored_rules(&mut conn, TENANT).await, expected_rules());
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_tenant_made_before_the_migration_gets_them_too() {
    let rows = "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES (5, 'Existing')";
    let (db, rest) = TestDb::migrated_over(BEFORE_ROLES, rows).await;
    assert_eq!(rest, Ok(()));
    let mut conn = db.connect_as_app_for(EXISTING_TENANT).await;
    assert_eq!(sorted(role_names(&mut conn, EXISTING_TENANT).await), expected_roles());
    assert_eq!(stored_rules(&mut conn, EXISTING_TENANT).await, expected_rules());
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_defaults_table_holds_the_record_types_default_rules() {
    let db = TestDb::new().await;
    let rows = sqlx::query(
        "SELECT record_type::text, role_name::text, if_owner, \"read\", \"write\", \"create\", \
                \"delete\", \"submit\", \"cancel\", \"amend\", \"report\", \"export\" \
           FROM permission_defaults",
    )
    .fetch_all(&db.pool)
    .await
    .expect("read the defaults");
    let order = [
        PermissionType::Read,
        PermissionType::Write,
        PermissionType::Create,
        PermissionType::Delete,
        PermissionType::Submit,
        PermissionType::Cancel,
        PermissionType::Amend,
        PermissionType::Report,
        PermissionType::Export,
    ];
    let stored: BTreeSet<RuleFacts> = rows
        .iter()
        .map(|row| {
            let granted = (3_usize..)
                .zip(order)
                .filter(|(index, _)| row.get::<bool, _>(*index))
                .map(|(_, kind)| kind.as_str().to_owned())
                .collect();
            (row.get(0), row.get(1), row.get(2), granted)
        })
        .collect();
    assert_eq!(stored, expected_rules());
    db.drop_db().await;
}

/// Creates `OTHER_TENANT`, which gets its roles and rules with it.
async fn add_other_tenant(db: &TestDb) {
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO tenants (id, name) OVERRIDING SYSTEM VALUE VALUES ({OTHER_TENANT}, 'Other'); \
         {SYNC_IDS}"
    )))
    .execute(&db.pool)
    .await
    .expect("create the other tenant");
}

async fn add_role(conn: &mut PgConnection, tenant: i64, role: &str) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO \"role\" (tenant_id, name, role_name) VALUES ($1, $2, $2) RETURNING id",
    )
    .bind(tenant)
    .bind(role)
    .fetch_one(conn)
    .await
}

#[tokio::test]
async fn a_role_name_is_unique_per_tenant_and_reusable_across_tenants() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.connect_as_app().await;
    add_role(&mut conn, TENANT, "Clerk").await.expect("the first Clerk");
    let again = add_role(&mut conn, TENANT, "Clerk").await.expect_err("a second Clerk");
    assert_eq!(sqlstate(&again).as_deref(), Some(UNIQUE_VIOLATION));
    let mut there = db.connect_as_app_for(OTHER_TENANT).await;
    add_role(&mut there, OTHER_TENANT, "Clerk").await.expect("another tenant's Clerk");
    drop(there);
    let untrimmed = add_role(&mut conn, TENANT, " Clerk").await.expect_err("an untrimmed name");
    assert_eq!(sqlstate(&untrimmed).as_deref(), Some(CHECK_VIOLATION));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_standard_roles_cannot_be_disabled_renamed_or_deleted() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    for statement in [
        "UPDATE \"role\" SET disabled = true WHERE tenant_id = $1 AND role_name = 'All'",
        "UPDATE \"role\" SET name = 'Admin', role_name = 'Admin' \
          WHERE tenant_id = $1 AND role_name = 'System Manager'",
        "DELETE FROM \"role\" WHERE tenant_id = $1 AND role_name = 'All'",
    ] {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    drop(conn);
    db.drop_db().await;
}

/// Adds a rule of `TENANT` for `role` on `record_type`, setting each `(column, value)` given and
/// leaving the rest at their defaults. The columns are fixed text from the test.
async fn add_rule(
    conn: &mut PgConnection,
    (role, record_type): (i64, &str),
    flags: &[(&str, bool)],
) -> Result<(), sqlx::Error> {
    let columns: Vec<String> = flags.iter().map(|(column, _)| format!(", \"{column}\"")).collect();
    let values: Vec<String> = flags.iter().map(|(_, value)| format!(", {value}")).collect();
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO permission_rule (tenant_id, name, \"role\", record_type{}) \
         VALUES ($1, md5(random()::text), $2, $3{})",
        columns.concat(),
        values.concat()
    )))
    .bind(TENANT)
    .bind(role)
    .bind(record_type)
    .execute(conn)
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_stored_rule_may_not_grant_what_frappe_refuses() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let clerk = add_role(&mut conn, TENANT, "Clerk").await.expect("add the role");
    for flags in [
        &[("read", false), ("export", true)][..],
        &[("read", true), ("submit", true), ("cancel", true)],
        &[("read", true), ("cancel", true)],
        &[("read", false), ("write", true)],
    ] {
        let error = add_rule(&mut conn, (clerk, "company"), flags).await.expect_err("refused");
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION), "{flags:?}");
    }
    add_rule(&mut conn, (clerk, "company"), &[("write", true)]).await.expect("a sound rule");
    let again = add_rule(&mut conn, (clerk, "company"), &[]).await.expect_err("a second rule");
    assert_eq!(sqlstate(&again).as_deref(), Some(UNIQUE_VIOLATION));
    let bad_type = add_rule(&mut conn, (clerk, "Company; --"), &[]).await.expect_err("bad name");
    assert_eq!(sqlstate(&bad_type).as_deref(), Some(CHECK_VIOLATION));
    drop(conn);
    db.drop_db().await;
}

/// Creates a user of `tenant` with `email` and gives them `roles` (by name), returning who they
/// are.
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

/// Asks whether `user` may do `operation` to the company `key` names.
async fn on_company(
    conn: &mut PgConnection,
    user: Principal,
    (operation, key): (PermissionType, RecordKey<'_>),
) -> Result<(), PermissionError> {
    let subject = Subject::Stored(key);
    let request = Request { principal: user, record_type: "company", operation, subject };
    authorize(conn, &schema(), &request).await
}

fn refusal(answer: Result<(), PermissionError>) -> Option<Refusal> {
    match answer {
        Err(PermissionError::Refused(refusal)) => Some(refusal),
        _ => None,
    }
}

#[tokio::test]
async fn a_user_restricted_to_one_company_cannot_reach_another_by_id_or_by_name() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &["Accounts Manager"])).await;
    restrict_to_company(&mut conn, user, COMPANY).await;
    for operation in [PermissionType::Read, PermissionType::Write, PermissionType::Delete] {
        for key in [RecordKey::Id(OTHER_COMPANY), RecordKey::Name("Other Co")] {
            let answer = on_company(&mut conn, user, (operation, key)).await;
            assert_eq!(refusal(answer), Some(Refusal::RestrictedRecord), "{operation:?} {key:?}");
        }
        for key in [RecordKey::Id(COMPANY), RecordKey::Name("Test Co")] {
            let answer = on_company(&mut conn, user, (operation, key)).await;
            assert!(answer.is_ok(), "{operation:?} {key:?}: {answer:?}");
        }
    }
    let nobody = (PermissionType::Read, RecordKey::Name("Nobody"));
    let missing = on_company(&mut conn, user, nobody).await;
    assert!(matches!(missing, Err(PermissionError::NotFound)), "{missing:?}");
    drop(conn);
    db.drop_db().await;
}

/// The ids of `TENANT`'s companies `user` may list, through erpcraft-permissions' filter.
async fn listed_companies(
    conn: &mut PgConnection,
    user: Principal,
) -> Result<Vec<i64>, PermissionError> {
    let filter = list_filter(conn, &schema(), (user, "company", 1)).await?;
    let sql = format!("SELECT id FROM company WHERE {} ORDER BY id", filter.sql());
    let rows = filter.bind_to(sqlx::query(AssertSqlSafe(sql))).fetch_all(conn).await?;
    Ok(rows.iter().map(|row| row.get::<i64, _>(0)).collect())
}

#[tokio::test]
async fn the_list_filter_lists_only_the_companies_a_user_may_read() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let free = add_user(&mut conn, TENANT, ("free@example.com", &["Accounts User"])).await;
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts User"])).await;
    let nobody = add_user(&mut conn, TENANT, ("nobody@example.com", &[])).await;
    restrict_to_company(&mut conn, held, COMPANY).await;
    assert_eq!(listed_companies(&mut conn, free).await.unwrap(), [COMPANY, OTHER_COMPANY]);
    assert_eq!(listed_companies(&mut conn, held).await.unwrap(), [COMPANY]);
    let refused = listed_companies(&mut conn, nobody).await;
    assert!(matches!(refused, Err(PermissionError::Refused(Refusal::NoRule))), "{refused:?}");
    // Every listed row is one reading alone allows.
    for id in listed_companies(&mut conn, held).await.unwrap() {
        let answer = on_company(&mut conn, held, (PermissionType::Read, RecordKey::Id(id))).await;
        assert!(answer.is_ok(), "company {id}: {answer:?}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn another_tenants_roles_and_rules_never_apply() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.connect_as_app().await;
    // The other tenant's Clerk may read companies; this tenant's Clerk has no rule.
    add_role(&mut conn, TENANT, "Clerk").await.expect("this tenant's Clerk");
    // The other tenant's rows are written, and asked about, as the server would: on a connection
    // acting for that tenant.
    let mut there = db.connect_as_app_for(OTHER_TENANT).await;
    let other_clerk = add_role(&mut there, OTHER_TENANT, "Clerk").await.expect("the other Clerk");
    sqlx::query(
        "INSERT INTO permission_rule (tenant_id, name, \"role\", record_type) \
         VALUES ($1, 'other-clerk-company', $2, 'company')",
    )
    .bind(OTHER_TENANT)
    .bind(other_clerk)
    .execute(&mut there)
    .await
    .expect("the other tenant's rule");
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &["Clerk"])).await;
    let answer = on_company(&mut conn, user, (PermissionType::Read, RecordKey::Id(COMPANY))).await;
    assert_eq!(refusal(answer), Some(Refusal::NoRule));
    // Asked as the other tenant, the user is unknown there and has no roles at all.
    let elsewhere = Principal { tenant_id: TenantId(OTHER_TENANT), ..user };
    let currency = Request {
        principal: elsewhere,
        record_type: "currency",
        operation: PermissionType::Read,
        subject: Subject::RecordType,
    };
    let answer = authorize(&mut there, &schema(), &currency).await;
    assert_eq!(refusal(answer), Some(Refusal::NoRule));
    drop(there);
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_disabled_user_and_a_disabled_role_grant_nothing() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &["Accounts User"])).await;
    let read = (PermissionType::Read, RecordKey::Id(COMPANY));
    assert!(on_company(&mut conn, user, read).await.is_ok());
    sqlx::query("UPDATE \"role\" SET disabled = true WHERE tenant_id = $1 AND role_name = $2")
        .bind(TENANT)
        .bind("Accounts User")
        .execute(&mut conn)
        .await
        .expect("disable the role");
    assert_eq!(refusal(on_company(&mut conn, user, read).await), Some(Refusal::NoRule));
    sqlx::query("UPDATE \"role\" SET disabled = false WHERE tenant_id = $1 AND role_name = $2")
        .bind(TENANT)
        .bind("Accounts User")
        .execute(&mut conn)
        .await
        .expect("enable the role");
    sqlx::query("UPDATE \"user\" SET enabled = false WHERE tenant_id = $1 AND id = $2")
        .bind(TENANT)
        .bind(user.user_id.0)
        .execute(&mut conn)
        .await
        .expect("disable the user");
    assert_eq!(refusal(on_company(&mut conn, user, read).await), Some(Refusal::NoRule));
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn a_user_permission_is_not_repeated_and_names_a_record_type() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &[])).await;
    restrict_to_company(&mut conn, user, COMPANY).await;
    for (statement, code) in [
        // The same restriction again (Frappe's `validate_user_permission`).
        (
            "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
             VALUES ($1, 'again', $2, 'company', 1)",
            UNIQUE_VIOLATION,
        ),
        // Applicable for one record type, yet flagged for all.
        (
            "INSERT INTO user_permission \
               (tenant_id, name, \"user\", allow, for_value, applicable_for) \
             VALUES ($1, 'mixed', $2, 'company', 2, 'sales_invoice')",
            CHECK_VIOLATION,
        ),
        // Not a record type's name.
        (
            "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
             VALUES ($1, 'bad', $2, 'Company', 2)",
            CHECK_VIOLATION,
        ),
    ] {
        let error = sqlx::query(statement)
            .bind(TENANT)
            .bind(user.user_id.0)
            .execute(&mut conn)
            .await
            .expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(code), "{statement}");
    }
    drop(conn);
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_role_manages_roles_and_rules_but_not_the_defaults_or_the_seeding() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    let user = add_user(&mut conn, TENANT, ("ana@example.com", &["System Manager"])).await;
    let clerk = add_role(&mut conn, TENANT, "Clerk").await.expect("insert a role");
    add_rule(&mut conn, (clerk, "company"), &[]).await.expect("insert a rule");
    restrict_to_company(&mut conn, user, COMPANY).await;
    for statement in [
        "UPDATE \"role\" SET disabled = true WHERE tenant_id = $1 AND role_name = 'Clerk'",
        "UPDATE permission_rule SET \"report\" = true WHERE tenant_id = $1",
        "UPDATE user_permission SET for_value = 2 WHERE tenant_id = $1",
        "DELETE FROM user_permission WHERE tenant_id = $1",
        "DELETE FROM user__roles WHERE tenant_id = $1",
        "DELETE FROM permission_rule WHERE tenant_id = $1 AND record_type = 'company'",
        "DELETE FROM \"role\" WHERE tenant_id = $1 AND role_name = 'Clerk'",
    ] {
        sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect(statement);
    }
    let defaults: i64 = sqlx::query_scalar("SELECT count(*) FROM permission_defaults")
        .fetch_one(&mut conn)
        .await
        .expect("read the defaults");
    assert!(defaults > 0);
    for statement in [
        "DELETE FROM permission_defaults WHERE $1 > 0",
        "SELECT tenant_add_standard_permissions($1)",
    ] {
        let error =
            sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    drop(conn);
    db.drop_db().await;
}
