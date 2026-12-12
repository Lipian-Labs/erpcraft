// SPDX-License-Identifier: AGPL-3.0-only
//! The roles behind the ledger's insert-only rule (`migrations/20261210100000_ledger_roles.sql`):
//! `erpcraft_owner` owns every ledger object, `erpcraft_app` may only read and append, and the
//! migration refuses to adopt an application role that could do more. Raw SQL, as in
//! `ledger_constraints.rs`.
//!
//! The roles are cluster-wide and shared by every test, so no test gives `erpcraft_app` itself bad
//! privileges (every other test's migration would then refuse it). The adoption checks live in
//! `ledger_check_app_role`, which the tests run on throwaway roles of their own instead.
//!
//! Needs `ERPCRAFT_TEST_DATABASE_URL` (see `common/mod.rs`). Built only with
//! `--features postgres-tests`.
// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection, Row};

use common::{
    APP_ROLE, CHECK_VIOLATION, COMPANY, INSUFFICIENT_PRIVILEGE, INVALID_ROLE_SPECIFICATION,
    MIGRATIONS, OWNER_ROLE, TENANT, TestDb, USD, admin_options, drop_database, insert_journal, post,
    sqlstate, unique_name,
};
use erpcraft_db::MIGRATOR;

/// Runs each statement on `conn`, failing the test on the first error. The statements are built
/// by the tests from fixed text and names made by [`unique_name`].
async fn run_all(conn: &mut PgConnection, statements: &[String]) {
    for statement in statements {
        sqlx::raw_sql(AssertSqlSafe(statement.clone())).execute(&mut *conn).await.expect(statement);
    }
}

/// Runs the migration's application-role check on `role`.
async fn check_app_role(db: &TestDb, role: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT ledger_check_app_role($1::name, current_schema())")
        .bind(role)
        .execute(&db.pool)
        .await
        .map(|_| ())
}

/// A NOLOGIN role of this test's own, given `grants` (each with `{role}` for its name), checked,
/// then dropped after `revokes`. Returns the check's result.
async fn check_throwaway_role(
    db: &TestDb,
    grants: &[&str],
    revokes: &[&str],
) -> Result<(), sqlx::Error> {
    let role = unique_name("erpcraft_check");
    let mut conn = db.pool.acquire().await.expect("connection");
    let mut setup = vec![format!("CREATE ROLE {role} NOLOGIN")];
    setup.extend(grants.iter().map(|grant| grant.replace("{role}", &role)));
    run_all(&mut conn, &setup).await;
    let checked = check_app_role(db, &role).await;
    let mut teardown: Vec<String> =
        revokes.iter().map(|revoke| revoke.replace("{role}", &role)).collect();
    teardown.push(format!("DROP ROLE {role}"));
    run_all(&mut conn, &teardown).await;
    checked
}

#[tokio::test]
async fn owner_role_owns_the_ledger_tables() {
    let db = TestDb::new().await;
    let owners: Vec<(String, String)> = sqlx::query_as(
        "SELECT tablename::text, tableowner::text FROM pg_tables \
          WHERE tablename IN ('ledger_journals', 'ledger_postings') ORDER BY tablename",
    )
    .fetch_all(&db.pool)
    .await
    .expect("read the owners");
    let expected = vec![
        ("ledger_journals".to_owned(), OWNER_ROLE.to_owned()),
        ("ledger_postings".to_owned(), OWNER_ROLE.to_owned()),
    ];
    assert_eq!(owners, expected);
    db.drop_db().await;
}

#[tokio::test]
async fn application_role_can_post_and_read_a_balanced_journal() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    // USD: 400 - 400 = 0.
    let mut tx = conn.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("the application may insert a journal");
    for (account, amount) in [(1_i64, "400"), (2, "-400")] {
        sqlx::query(
            "INSERT INTO ledger_postings \
             (tenant_id, company_id, journal_id, account_id, currency, amount) \
             VALUES ($1, $2, $3, $4, $5, $6::numeric)",
        )
        .bind(TENANT)
        .bind(COMPANY)
        .bind(journal)
        .bind(account)
        .bind(USD)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .expect("the application may insert a posting");
    }
    tx.commit().await.expect("a balanced journal commits as the application role");
    let lines: i64 = sqlx::query("SELECT count(*) FROM ledger_postings")
        .fetch_one(&mut conn)
        .await
        .expect("the application may read the ledger")
        .get(0);
    assert_eq!(lines, 2);
    conn.close().await.expect("close");
    db.drop_db().await;
}

#[tokio::test]
async fn application_role_cannot_change_or_unguard_the_ledger() {
    let db = TestDb::new().await;
    post(&db.pool, &[(1, USD, "1000"), (2, USD, "-1000")])
        .await
        .expect("a balanced journal commits");
    let mut conn = db.connect_as_app().await;
    // Refused for want of privilege (42501), before any trigger runs: the insert-only triggers
    // would raise 23001 instead.
    let statements = [
        "UPDATE ledger_postings SET amount = 0",
        "DELETE FROM ledger_postings",
        "TRUNCATE ledger_postings",
        "UPDATE ledger_journals SET recorded_at = now()",
        "DELETE FROM ledger_journals",
        "TRUNCATE ledger_journals CASCADE",
        "ALTER TABLE ledger_postings DISABLE TRIGGER ledger_postings_balanced",
        "ALTER TABLE ledger_postings DISABLE TRIGGER ALL",
        "ALTER TABLE ledger_journals DISABLE TRIGGER ledger_journals_insert_only",
        "DROP TRIGGER ledger_postings_insert_only ON ledger_postings",
        "ALTER FUNCTION ledger_postings_check_balanced() OWNER TO erpcraft_app",
        "SET session_replication_role = replica",
    ];
    for statement in statements {
        let err = sqlx::raw_sql(statement).execute(&mut conn).await.expect_err(statement);
        assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}: {err}");
    }
    conn.close().await.expect("close");
    assert_eq!(db.count("ledger_postings").await, 2);
    assert_eq!(db.count("ledger_journals").await, 1);
    let disabled: i64 = sqlx::query(
        "SELECT count(*) FROM pg_trigger \
          WHERE tgrelid IN ('ledger_journals'::regclass, 'ledger_postings'::regclass) \
            AND tgenabled <> 'O'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("count the disabled triggers")
    .get(0);
    assert_eq!(disabled, 0, "every ledger trigger is still enabled");
    db.drop_db().await;
}

#[tokio::test]
async fn application_role_cannot_create_temporary_tables() {
    let db = TestDb::new().await;
    let mut conn = db.connect_as_app().await;
    // TEMPORARY is revoked from PUBLIC on the database and never granted to the application, so
    // it cannot make a temporary look-alike of a ledger table.
    let err = sqlx::raw_sql("CREATE TEMP TABLE ledger_postings (journal_id bigint)")
        .execute(&mut conn)
        .await
        .expect_err("the application may not create temporary tables");
    assert_eq!(sqlstate(&err).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{err}");
    conn.close().await.expect("close");
    db.drop_db().await;
}

#[tokio::test]
async fn temporary_look_alike_does_not_fool_the_balance_check() {
    let db = TestDb::new().await;
    // Defence in depth: even granted TEMPORARY, the application cannot shadow ledger_postings for
    // the balance check, whose search_path is pinned with pg_temp last.
    db.pool
        .execute(AssertSqlSafe(format!("GRANT TEMPORARY ON DATABASE {} TO {APP_ROLE}", db.name)))
        .await
        .expect("grant TEMPORARY for this test only");
    let mut conn = db.connect_as_app().await;
    sqlx::raw_sql(
        "CREATE TEMP TABLE ledger_postings (journal_id bigint, currency smallint, amount numeric)",
    )
    .execute(&mut conn)
    .await
    .expect("create the look-alike");
    // USD: 500, inserted into the real table by its schema-qualified name.
    let script = "BEGIN;
        INSERT INTO public.ledger_journals (tenant_id, company_id) VALUES (1, 1);
        INSERT INTO public.ledger_postings
            (tenant_id, company_id, journal_id, account_id, currency, amount)
            SELECT 1, 1, max(id), 1, 840, 500 FROM public.ledger_journals;
        COMMIT;";
    let err = sqlx::raw_sql(script)
        .execute(&mut conn)
        .await
        .expect_err("COMMIT refuses the unbalanced journal");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    conn.close().await.expect("close");
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn fresh_database_gives_no_temporary_or_create_to_public_or_the_application() {
    let db = TestDb::new().await;
    // The migration verifies this itself and fails otherwise; read it back from the catalogs.
    let (public_grants, app_temp, app_create): (i64, bool, bool) = sqlx::query_as(
        "SELECT \
           (SELECT count(*) FROM pg_database AS d, \
                   aclexplode(coalesce(d.datacl, acldefault('d', d.datdba))) AS a \
             WHERE d.datname = current_database() AND a.grantee = 0 \
               AND a.privilege_type = 'TEMPORARY') \
         + (SELECT count(*) FROM pg_namespace AS n, \
                   aclexplode(coalesce(n.nspacl, acldefault('n', n.nspowner))) AS a \
             WHERE n.nspname = current_schema() AND a.grantee = 0 \
               AND a.privilege_type = 'CREATE'), \
           has_database_privilege('erpcraft_app', current_database(), 'TEMPORARY'), \
           has_schema_privilege('erpcraft_app', current_schema(), 'CREATE')",
    )
    .fetch_one(&db.pool)
    .await
    .expect("read the privileges");
    assert_eq!((public_grants, app_temp, app_create), (0, false, false));
    db.drop_db().await;
}

#[tokio::test]
async fn check_accepts_a_plain_role() {
    let db = TestDb::new().await;
    // The baseline for the refusals below: a bare NOLOGIN role passes.
    check_throwaway_role(&db, &[], &[]).await.expect("a plain NOLOGIN role is accepted");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_that_may_set_session_replication_role() {
    let db = TestDb::new().await;
    // replica switches the ledger triggers off; Postgres 15 and later can grant it to anyone.
    let err = check_throwaway_role(
        &db,
        &["GRANT SET ON PARAMETER session_replication_role TO {role}"],
        &["REVOKE SET ON PARAMETER session_replication_role FROM {role}"],
    )
    .await
    .expect_err("a role that may switch the triggers off is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_member_of_pg_write_all_data() {
    let db = TestDb::new().await;
    // pg_write_all_data gives UPDATE and DELETE everywhere, ledger_balance_pending included.
    let err = check_throwaway_role(&db, &["GRANT pg_write_all_data TO {role}"], &[])
        .await
        .expect_err("a role that inherits write access is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_with_delete_on_the_pending_marks() {
    let db = TestDb::new().await;
    // A direct grant on ledger_balance_pending would let the role clear its own marks.
    let err = check_throwaway_role(
        &db,
        &["GRANT DELETE ON ledger_balance_pending TO {role}"],
        &["REVOKE ALL ON ledger_balance_pending FROM {role}"],
    )
    .await
    .expect_err("a role that may delete pending marks is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_with_a_column_privilege_on_the_pending_marks() {
    let db = TestDb::new().await;
    // UPDATE on one column needs no SELECT: SET journal_id = 0 would move the role's own mark away
    // from its journal, and the deferred check would skip it.
    let err = check_throwaway_role(
        &db,
        &["GRANT UPDATE (journal_id) ON ledger_balance_pending TO {role}"],
        &["REVOKE ALL ON ledger_balance_pending FROM {role}"],
    )
    .await
    .expect_err("a role that may update a column of the pending marks is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_with_maintain_on_a_ledger_table() {
    let db = TestDb::new().await;
    // MAINTAIN (Postgres 17 and later) allows VACUUM FULL, CLUSTER, REINDEX and LOCK TABLE, whose
    // ACCESS EXCLUSIVE locks would block every posting.
    let err = check_throwaway_role(
        &db,
        &["GRANT MAINTAIN ON ledger_postings TO {role}"],
        &["REVOKE ALL ON ledger_postings FROM {role}"],
    )
    .await
    .expect_err("a role that may lock a ledger table is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_that_is_a_member_of_another_role() {
    let db = TestDb::new().await;
    // Through any membership the role could SET ROLE to an owner, whose rights no ACL shows; the
    // application role is joined by login roles and joins nothing. Dropping the group first
    // removes the membership before the role itself is dropped.
    let err = check_throwaway_role(
        &db,
        &["CREATE ROLE {role}_group NOLOGIN", "GRANT {role}_group TO {role}"],
        &["DROP ROLE {role}_group"],
    )
    .await
    .expect_err("a role that is a member of another role is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

#[tokio::test]
async fn check_refuses_a_role_that_owns_the_ledger_schema() {
    let db = TestDb::new().await;
    // An owner's rights come from ownership, not the ACL: a role owning the schema passed as the
    // ledger schema is refused before any table is looked at.
    let role = unique_name("erpcraft_check");
    let schema = unique_name("erpcraft_schema");
    let mut conn = db.pool.acquire().await.expect("connection");
    let setup = [
        format!("CREATE ROLE {role} NOLOGIN"),
        format!("CREATE SCHEMA {schema} AUTHORIZATION {role}"),
    ];
    run_all(&mut conn, &setup).await;
    let checked = sqlx::query("SELECT ledger_check_app_role($1::name, $2::name)")
        .bind(&role)
        .bind(&schema)
        .execute(&mut *conn)
        .await;
    run_all(&mut conn, &[format!("DROP SCHEMA {schema}"), format!("DROP ROLE {role}")]).await;
    drop(conn);
    let err = checked.expect_err("a role that owns the ledger schema is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(INVALID_ROLE_SPECIFICATION), "{err}");
    db.drop_db().await;
}

/// The migrations, run by a runner that is not a superuser: it owns its database and holds
/// erpcraft_owner WITH SET TRUE, INHERIT FALSE, the least the migration header asks for. Holds
/// [`MIGRATIONS`] exclusively, because while the runner is a member of the cluster-wide
/// erpcraft_owner every other migration would (rightly) refuse to run.
#[tokio::test]
async fn migrations_run_as_a_non_superuser_runner() {
    let exclusive = MIGRATIONS.write().await;
    let admin = admin_options();
    // Mixed case, so it must be quoted in SQL: the migration must look roles up by exact name.
    let runner = format!("ERPCraft{}", unique_name("_runner"));
    // A throwaway test credential for a role dropped at the end of this test.
    let password = unique_name("test_only");
    let database = unique_name("erpcraft_test");
    let mut conn = PgConnection::connect_with(&admin).await.expect("connect");
    let mut setup: Vec<String> = [OWNER_ROLE, APP_ROLE]
        .iter()
        .map(|role| {
            format!(
                "DO $$ BEGIN CREATE ROLE {role} NOLOGIN; \
                 EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$"
            )
        })
        .collect();
    setup.push(format!("CREATE ROLE \"{runner}\" LOGIN PASSWORD '{password}'"));
    setup.push(format!("GRANT {OWNER_ROLE} TO \"{runner}\" WITH INHERIT FALSE, SET TRUE"));
    setup.push(format!("CREATE DATABASE {database} OWNER \"{runner}\""));
    run_all(&mut conn, &setup).await;
    // The ledger lives in a schema named after the runner, first in its "$user" search_path: under
    // SET ROLE erpcraft_owner "$user" means another schema, so the migration must name its schema.
    let mut in_database = PgConnection::connect_with(&admin.clone().database(&database))
        .await
        .expect("connect to the runner's database");
    let schema = format!("CREATE SCHEMA \"{runner}\" AUTHORIZATION \"{runner}\"");
    run_all(&mut in_database, &[schema]).await;
    in_database.close().await.expect("close");

    let as_runner = admin.clone().database(&database).username(&runner).password(&password);
    let mut runner_conn =
        PgConnection::connect_with(&as_runner).await.expect("connect as the runner");
    let migrated = MIGRATOR.run(&mut runner_conn).await;
    runner_conn.close().await.expect("close");

    let mut check = PgConnection::connect_with(&admin.clone().database(&database))
        .await
        .expect("connect to the runner's database");
    let state: Option<(String, String, String, bool, bool)> = sqlx::query_as(
        "SELECT pg_get_userbyid(j.relowner)::text, pg_get_userbyid(p.relowner)::text, \
                pg_get_userbyid(b.relowner)::text, \
                has_table_privilege('erpcraft_app', $1 || '.ledger_postings', 'INSERT'), \
                has_table_privilege('erpcraft_app', $1 || '.ledger_postings', 'UPDATE') \
           FROM pg_class AS j, pg_class AS p, pg_class AS b \
          WHERE j.oid = to_regclass($1 || '.ledger_journals') \
            AND p.oid = to_regclass($1 || '.ledger_postings') \
            AND b.oid = to_regclass($1 || '.ledger_balance_pending')",
    )
    // The runner's schema, quoted by hand: its name is letters, digits and underscores.
    .bind(format!("\"{runner}\""))
    .fetch_optional(&mut check)
    .await
    .expect("read the owners and grants");
    check.close().await.expect("close");

    drop_database(&mut conn, &database).await;
    let teardown = [
        format!("REVOKE {OWNER_ROLE} FROM \"{runner}\""),
        format!("DROP ROLE \"{runner}\""),
    ];
    run_all(&mut conn, &teardown).await;
    conn.close().await.expect("close");
    drop(exclusive);

    migrated.expect("the migrations run as a runner that is not a superuser");
    let owner = OWNER_ROLE.to_owned();
    assert_eq!(state, Some((owner.clone(), owner.clone(), owner, true, false)));
}
