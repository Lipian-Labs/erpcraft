// SPDX-License-Identifier: AGPL-3.0-only
//! The set-up program against Postgres: `migrate` and its status on an empty database, twice
//! and twice at once, a changed migration, a second run giving up on the first's lock; `tenant
//! create` and `tenant list`; `user create`
//! signed in with afterwards; and the refusals (a duplicate, a weak password, an unknown tenant or
//! role, a role short of privileges), each leaving nothing behind. The audit rows, and the
//! commands on an existing user, are in `accounts_postgres.rs`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use common::{
    MIGRATIONS, NotAsked, PASSWORD, Piped, TestDb, as_operator, migrated_by_admin, own_connection,
};
use erpcraft_admin::cli::{DEFAULT_ROLE, NewAdminUser};
use erpcraft_admin::migrate::{LockWait, apply, apply_within, read_status};
use erpcraft_admin::privileges::MissingPrivilege;
use erpcraft_admin::tenant::{Tenant, create_tenant, list_tenants};
use erpcraft_admin::user::create_user;
use erpcraft_admin::{AdminError, Exit};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::password::Password;
use erpcraft_auth::{AuthError, AuthService, SecondFactor, SignIn, TenantId};
use sqlx::migrate::Migrate;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection};

const TENANT_NAME: &str = "Acme Ltd";
const EMAIL: &str = "ana@example.com";

fn new_user(tenant: &str, roles: &[&str]) -> NewAdminUser {
    NewAdminUser {
        tenant: tenant.to_owned(),
        // Typed with capitals and spaces: stored trimmed and lower-cased, as erpcraft-auth does.
        email: " Ana@Example.com ".to_owned(),
        full_name: "Ana Example".to_owned(),
        roles: roles.iter().map(|role| (*role).to_owned()).collect(),
    }
}

/// The versions of erpcraft-db's migration files, read from their names (`<version>_<name>.sql`),
/// oldest first: the expected values, independent of the program's own list.
fn versions() -> Vec<i64> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../erpcraft-db/migrations");
    let mut versions: Vec<i64> = std::fs::read_dir(&folder)
        .expect("read erpcraft-db's migrations folder")
        .map(|entry| entry.expect("a folder entry").file_name().into_string().expect("a name"))
        .filter(|name| name.ends_with(".sql") && !name.ends_with(".down.sql"))
        .map(|name| {
            let (version, _) = name.split_once('_').expect("a <version>_<name>.sql file");
            version.parse().expect("a numeric version")
        })
        .collect();
    versions.sort_unstable();
    versions
}

/// Users of `tenant` with [`EMAIL`].
async fn users_with_email(pool: &PgPool, tenant: i64) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM \"user\" WHERE tenant_id = $1 AND email = $2")
        .bind(tenant)
        .bind(EMAIL)
        .fetch_one(pool)
        .await
        .expect("count the users")
}

#[tokio::test]
async fn migrate_applies_everything_once_then_has_nothing_to_do() {
    let db = TestDb::empty().await;
    let shared = MIGRATIONS.read().await;
    let mut conn = own_connection(&db).await;
    let before = read_status(&mut conn).await.expect("status of an empty database");
    let first = apply(&mut conn).await.expect("migrate");
    let second = apply(&mut conn).await.expect("migrate again");
    let after = read_status(&mut conn).await.expect("status after");
    drop(shared);
    conn.close().await.expect("close");
    db.drop_db().await;

    assert_eq!(before.pending(), versions().len());
    assert!(before.problem().is_none());
    let applied: Vec<i64> = first.iter().map(|entry| entry.version).collect();
    assert_eq!(applied, versions());
    assert!(second.is_empty(), "nothing is left to apply: {second:?}");
    assert_eq!(after.pending(), 0);
    assert!(after.problem().is_none());
}

#[tokio::test]
async fn two_runs_at_once_apply_each_migration_once() {
    let db = TestDb::empty().await;
    let shared = MIGRATIONS.read().await;
    let (mut one, mut other) = (own_connection(&db).await, own_connection(&db).await);
    let (first, second) = tokio::join!(apply(&mut one), apply(&mut other));
    drop(shared);
    one.close().await.expect("close");
    other.close().await.expect("close");
    db.drop_db().await;

    let mut applied: Vec<i64> = first.expect("one run").iter().map(|entry| entry.version).collect();
    applied.extend(second.expect("the other run").iter().map(|entry| entry.version));
    applied.sort_unstable();
    assert_eq!(applied, versions(), "each migration is applied by exactly one run");
}

#[tokio::test]
async fn a_changed_migration_stops_migrate_and_shows_in_the_status() {
    let db = migrated_by_admin().await;
    let changed = versions().first().copied().expect("at least one migration");
    sqlx::query("UPDATE _sqlx_migrations SET checksum = '\\x00'::bytea WHERE version = $1")
        .bind(changed)
        .execute(&db.pool)
        .await
        .expect("change the recorded checksum");
    let shared = MIGRATIONS.read().await;
    let mut conn = own_connection(&db).await;
    let migrated = apply(&mut conn).await;
    // After an error the connection may hold the migrator's lock: it is dropped, not reused.
    drop(conn);
    drop(shared);
    let mut conn = own_connection(&db).await;
    let status = read_status(&mut conn).await.expect("status");
    conn.close().await.expect("close");
    db.drop_db().await;

    let error = migrated.unwrap_err();
    assert!(matches!(error, AdminError::MigrationModified { version } if version == changed));
    assert!(error.to_string().contains(&changed.to_string()));
    let problem = status.problem();
    assert!(
        matches!(problem, Some(AdminError::MigrationModified { version }) if version == changed)
    );
}

#[tokio::test]
async fn a_second_migrate_gives_up_while_the_first_holds_the_lock() {
    let db = migrated_by_admin().await;
    let shared = MIGRATIONS.read().await;
    let mut first = own_connection(&db).await;
    // What a run in progress holds: sqlx's own migration lock, on its session.
    first.lock().await.expect("the first run takes the lock");
    let mut second = own_connection(&db).await;
    let without_waiting = apply_within(&mut second, LockWait::seconds(0)).await;
    // After an error the connection is dropped, not reused.
    drop(second);
    let mut third = own_connection(&db).await;
    let after_a_second = apply_within(&mut third, LockWait::seconds(1)).await;
    drop(third);
    first.unlock().await.expect("the first run ends");
    let mut fourth = own_connection(&db).await;
    let once_free = apply_within(&mut fourth, LockWait::seconds(1)).await;
    drop(shared);
    first.close().await.expect("close");
    fourth.close().await.expect("close");
    db.drop_db().await;

    let refused = without_waiting.unwrap_err();
    assert!(matches!(refused, AdminError::MigrationRunning { waited_secs: 0, .. }), "{refused:?}");
    let refused = after_a_second.unwrap_err();
    assert!(matches!(refused, AdminError::MigrationRunning { waited_secs: 1, .. }), "{refused:?}");
    assert_eq!(refused.exit(), Exit::Failure);
    assert_eq!(
        refused.to_string(),
        "another migration is running: its lock was not released within 1 second(s), so nothing \
         was applied; run `erpcraft-admin migrate` again when it has finished, or wait longer \
         with --lock-timeout <seconds>"
    );
    let applied = once_free.expect("migrate once the lock is free");
    assert!(applied.is_empty(), "everything was applied before: {applied:?}");
}

#[tokio::test]
async fn a_tenant_is_created_with_what_its_triggers_add_and_listed() {
    let db = migrated_by_admin().await;
    let tenant =
        create_tenant(&as_operator(&db.pool), TENANT_NAME).await.expect("create the tenant");
    let duplicate = create_tenant(&as_operator(&db.pool), TENANT_NAME).await;
    let (roles, settings): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM \"role\" WHERE tenant_id = $1 \
                   AND role_name IN ('System Manager', 'All')), \
                (SELECT count(*) FROM tenant_settings WHERE tenant_id = $1)",
    )
    .bind(tenant.id)
    .fetch_one(&db.pool)
    .await
    .expect("read what the triggers made");
    let listed = list_tenants(&db.pool).await.expect("list the tenants");
    db.drop_db().await;

    assert_eq!(tenant.name, TENANT_NAME);
    assert_eq!((roles, settings), (2, 1));
    let error = duplicate.unwrap_err();
    assert!(matches!(error, AdminError::TenantExists(ref name) if name == TENANT_NAME));
    assert_eq!(error.exit(), Exit::AlreadyExists);
    assert_eq!(listed, [Tenant { id: tenant.id, name: TENANT_NAME.to_owned() }]);
}

#[tokio::test]
async fn a_new_user_signs_in_with_the_password_given() {
    let db = migrated_by_admin().await;
    let tenant =
        create_tenant(&as_operator(&db.pool), TENANT_NAME).await.expect("create the tenant");
    let new = new_user(TENANT_NAME, &[DEFAULT_ROLE]);
    let created = create_user(&as_operator(&db.pool), &new, &mut Piped::line(PASSWORD)).await;
    let auth = AuthService::new(db.pool.clone(), Arc::new(SystemClock)).expect("auth");
    let signed_in = auth
        .sign_in(
            TenantId(tenant.id),
            SignIn {
                email: EMAIL,
                password: Password::new(PASSWORD.to_owned()),
                client_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                second_factor: SecondFactor::NONE,
            },
        )
        .await;
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT r.role_name FROM user__roles AS h \
           JOIN \"role\" AS r ON r.tenant_id = h.tenant_id AND r.id = h.\"role\" \
          WHERE h.tenant_id = $1 ORDER BY h.idx",
    )
    .bind(tenant.id)
    .fetch_all(&db.pool)
    .await
    .expect("read the roles given");
    db.drop_db().await;

    let created = created.expect("create the user");
    assert_eq!((created.email.as_str(), created.tenant_id), (EMAIL, tenant.id));
    assert!(signed_in.is_ok(), "{signed_in:?}");
    assert_eq!(roles, [DEFAULT_ROLE]);
}

#[tokio::test]
async fn a_second_user_with_the_same_email_is_refused() {
    let db = migrated_by_admin().await;
    let tenant =
        create_tenant(&as_operator(&db.pool), TENANT_NAME).await.expect("create the tenant");
    let new = new_user(TENANT_NAME, &[DEFAULT_ROLE]);
    let admin = as_operator(&db.pool);
    create_user(&admin, &new, &mut Piped::line(PASSWORD)).await.expect("the first user");
    let again = create_user(&admin, &new, &mut Piped::line(PASSWORD)).await;
    let count = users_with_email(&db.pool, tenant.id).await;
    db.drop_db().await;

    let error = again.unwrap_err();
    assert!(matches!(error, AdminError::UserExists(ref email) if email == EMAIL), "{error:?}");
    assert_eq!(error.exit(), Exit::AlreadyExists);
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_weak_password_is_refused_with_nothing_left_behind() {
    let db = migrated_by_admin().await;
    let tenant =
        create_tenant(&as_operator(&db.pool), TENANT_NAME).await.expect("create the tenant");
    let new = new_user(TENANT_NAME, &[DEFAULT_ROLE]);
    let refused = create_user(&as_operator(&db.pool), &new, &mut Piped::line("too short")).await;
    let count = users_with_email(&db.pool, tenant.id).await;
    db.drop_db().await;

    let error = refused.unwrap_err();
    assert!(matches!(error, AdminError::Auth(AuthError::WeakPassword(_))), "{error:?}");
    assert_eq!(count, 0);
}

#[tokio::test]
async fn an_unknown_tenant_or_role_is_refused_before_the_password() {
    let db = migrated_by_admin().await;
    let tenant =
        create_tenant(&as_operator(&db.pool), TENANT_NAME).await.expect("create the tenant");
    let nobody = new_user("Nobody Ltd", &[DEFAULT_ROLE]);
    let admin = as_operator(&db.pool);
    let no_tenant = create_user(&admin, &nobody, &mut NotAsked).await;
    let roles = [DEFAULT_ROLE, "No Such Role"];
    let no_role = create_user(&admin, &new_user(TENANT_NAME, &roles), &mut NotAsked).await;
    let count = users_with_email(&db.pool, tenant.id).await;
    db.drop_db().await;

    assert!(matches!(no_tenant, Err(AdminError::UnknownTenant(ref name)) if name == "Nobody Ltd"));
    assert!(matches!(no_role, Err(AdminError::UnknownRole(ref role)) if role == "No Such Role"));
    assert_eq!(count, 0);
}

#[tokio::test]
async fn tenants_wait_for_the_migrations() {
    let db = TestDb::empty().await;
    let refused = create_tenant(&as_operator(&db.pool), TENANT_NAME).await;
    db.drop_db().await;

    // The cluster-wide owner role exists once any test has migrated; on a cluster where none has
    // yet, the refusal comes one step earlier. Either way nothing is created.
    let error = refused.unwrap_err();
    let expected = matches!(
        error,
        AdminError::NotMigrated { pending } if pending == versions().len()
    ) || matches!(error, AdminError::Privilege(MissingPrivilege::OwnerRoleMissing));
    assert!(expected, "{error:?}");
}

#[tokio::test]
async fn a_role_that_cannot_act_as_the_owner_is_told_so() {
    let db = migrated_by_admin().await;
    let role = unique_role();
    // A throwaway test credential for a role dropped at the end of this test.
    let password = common::unique_name("test_only");
    let mut admin = PgConnection::connect_with(&db.admin).await.expect("connect");
    let create = format!("CREATE ROLE {role} LOGIN PASSWORD '{password}'");
    admin.execute(AssertSqlSafe(create)).await.expect("create the plain role");
    let as_plain = db.admin.clone().database(&db.name).username(&role).password(&password);
    let pool = PgPoolOptions::new().max_connections(1).connect_with(as_plain).await;
    let pool = pool.expect("connect as the plain role");
    let tenant = create_tenant(&as_operator(&pool), TENANT_NAME).await;
    let mut conn = pool.acquire().await.expect("a connection").detach();
    let migrated = apply(&mut conn).await;
    drop(conn);
    pool.close().await;
    db.drop_db().await;
    admin.execute(AssertSqlSafe(format!("DROP ROLE {role}"))).await.expect("drop the role");
    admin.close().await.expect("close");

    let expected = MissingPrivilege::CannotActAsOwner(role.clone());
    assert!(matches!(tenant, Err(AdminError::Privilege(ref missing)) if *missing == expected));
    let expected = MissingPrivilege::NotDatabaseOwner(role);
    assert!(matches!(migrated, Err(AdminError::Privilege(ref missing)) if *missing == expected));
}

/// A role name no other test uses: a fixed lower-case prefix and two integers, safe in SQL.
fn unique_role() -> String {
    common::unique_name("erpcraft_test_plain")
}
