// SPDX-License-Identifier: AGPL-3.0-only
//! Tenant isolation in Postgres (#21, `20261227090000_tenant_isolation.sql`): every per-tenant
//! table carries the one `tenant_isolation` policy; the application role, acting for one tenant,
//! sees and writes none of another's rows, and acting for none sees no row at all; the
//! `SECURITY DEFINER` functions it may call either refuse any tenant but the transaction's or work
//! across tenants and refuse while one is set; and the setting ends with its transaction. Built
//! only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod isolation_fixture;

use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

use common::{
    INSUFFICIENT_PRIVILEGE, OTHER_TENANT, TENANT, TestDb, act_for, act_for_none, add_other_tenant,
    sqlstate,
};
use isolation_fixture::{CROSS_TENANT, GUARDED, QUEUED_DIGEST, SEEDED, TENANTLESS, seed};

/// The policy every per-tenant table carries, as `pg_policies` describes it.
const POLICY: &str = "tenant_isolation";

/// Every table of the schema, with whether it holds rows of a tenant (`tenants` itself, or a
/// `tenant_id` column), whether row-level security is enabled and forced, and whether the
/// application role may read any of its columns.
const TABLES: &str = "SELECT c.relname::text, \
       c.relname = 'tenants' OR EXISTS (SELECT FROM pg_attribute AS a \
            WHERE a.attrelid = c.oid AND a.attname = 'tenant_id' \
              AND a.attnum > 0 AND NOT a.attisdropped), \
       c.relrowsecurity, c.relforcerowsecurity, \
       has_any_column_privilege('erpcraft_app', c.oid, 'SELECT') \
     FROM pg_class AS c \
     WHERE c.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema()) \
       AND c.relkind IN ('r', 'p') \
     ORDER BY c.relname::text COLLATE \"C\"";

/// One table of [`TABLES`].
#[derive(Debug)]
struct Table {
    name: String,
    per_tenant: bool,
    row_security: bool,
    forced: bool,
    app_reads: bool,
}

/// A database with both tenants, each seeded in every per-tenant table.
async fn seeded() -> TestDb {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    seed(&db.pool, TENANT).await;
    seed(&db.pool, OTHER_TENANT).await;
    db
}

async fn tables(pool: &PgPool) -> Vec<Table> {
    let rows: Vec<(String, bool, bool, bool, bool)> =
        sqlx::query_as(TABLES).fetch_all(pool).await.expect("read the tables");
    rows.into_iter()
        .map(|(name, per_tenant, row_security, forced, app_reads)| Table {
            name,
            per_tenant,
            row_security,
            forced,
            app_reads,
        })
        .collect()
}

/// The column of `table` that holds its tenant: `id` for `tenants`, `tenant_id` for the rest.
fn tenant_column(table: &str) -> &'static str {
    if table == "tenants" { "id" } else { "tenant_id" }
}

/// Rows of `table` (a name read from the catalogue) that `conn` sees, of `tenant` alone or of
/// any tenant.
async fn count(conn: &mut PgConnection, table: &str, tenant: Option<i64>) -> i64 {
    assert!(table.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{table}");
    let column = tenant_column(table);
    let sql = format!(
        "SELECT count(*) FROM \"{table}\" WHERE $1::bigint IS NULL OR \"{column}\" = $1"
    );
    sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(tenant)
        .fetch_one(&mut *conn)
        .await
        .unwrap_or_else(|error| panic!("count the rows of {table}: {error}"))
}

/// A superuser connection of its own, acting for no tenant.
async fn connect_as_superuser(db: &TestDb) -> PgConnection {
    PgConnection::connect_with(&db.admin.clone().database(&db.name))
        .await
        .expect("connect to the test database")
}

/// The SQLSTATE `call` fails with, or `None` when it runs, binding `tenant` when given.
async fn run_call(
    conn: &mut PgConnection,
    call: &'static str,
    tenant: Option<i64>,
) -> Option<String> {
    let query = sqlx::query(call);
    let query = match tenant {
        Some(tenant) => query.bind(tenant),
        None => query,
    };
    query.execute(&mut *conn).await.err().map(|error| {
        sqlstate(&error).unwrap_or_else(|| panic!("{call} failed outside the database: {error}"))
    })
}

#[tokio::test]
async fn every_per_tenant_table_has_the_one_tenant_policy() {
    let db = TestDb::new().await;
    let all = tables(&db.pool).await;
    let tenantless: Vec<&str> =
        all.iter().filter(|t| !t.per_tenant).map(|t| t.name.as_str()).collect();
    assert_eq!(tenantless, TENANTLESS, "a table with no tenant came or went: decide its policy");
    let per_tenant: Vec<&Table> = all.iter().filter(|t| t.per_tenant).collect();
    assert!(per_tenant.iter().any(|t| t.name == "tenants"), "{per_tenant:?}");
    for table in per_tenant {
        assert!(table.row_security && !table.forced, "{table:?}");
        let policies: Vec<(String, String, String, Vec<String>, String, String)> = sqlx::query_as(
            "SELECT policyname::text, cmd, permissive, roles::text[], qual, with_check \
               FROM pg_policies WHERE schemaname = current_schema() AND tablename = $1",
        )
        .bind(&table.name)
        .fetch_all(&db.pool)
        .await
        .expect("read the policies");
        let check = format!("({} = current_tenant_id())", tenant_column(&table.name));
        let expected = (
            POLICY.to_owned(),
            "ALL".to_owned(),
            "PERMISSIVE".to_owned(),
            vec!["public".to_owned()],
            check.clone(),
            check,
        );
        assert_eq!(policies, [expected], "the policies of {}", table.name);
    }
    db.drop_db().await;
}

#[tokio::test]
async fn every_definer_function_the_application_may_call_is_decided() {
    let db = TestDb::new().await;
    let callable: Vec<String> = sqlx::query_scalar(
        "SELECT f.oid::regprocedure::text FROM pg_proc AS f \
          WHERE f.pronamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema()) \
            AND f.prosecdef AND f.prorettype <> 'trigger'::regtype \
            AND has_function_privilege('erpcraft_app', f.oid, 'EXECUTE') \
          ORDER BY f.oid::regprocedure::text COLLATE \"C\"",
    )
    .fetch_all(&db.pool)
    .await
    .expect("read the functions");
    let mut decided: Vec<&str> = GUARDED
        .iter()
        .map(|f| f.signature)
        .chain(CROSS_TENANT.iter().map(|f| f.signature))
        .collect();
    decided.sort_unstable();
    assert_eq!(callable, decided, "decide whether each new function takes the tenant guard");
    db.drop_db().await;
}

#[tokio::test]
async fn the_application_sees_only_the_tenant_it_acts_for() {
    let db = seeded().await;
    let readable: Vec<String> = tables(&db.pool)
        .await
        .into_iter()
        .filter(|t| t.per_tenant && t.app_reads)
        .map(|t| t.name)
        .collect();
    let seeded_names: Vec<&str> = SEEDED.iter().map(|(name, _)| *name).collect();
    assert_eq!(readable, seeded_names, "seed every per-tenant table the application may read");
    let mut superuser = connect_as_superuser(&db).await;
    let mut app = db.connect_as_app().await;
    let mut nobody = db.connect_as_app_without_tenant().await;
    for table in &readable {
        let own = count(&mut superuser, table, Some(TENANT)).await;
        let others = count(&mut superuser, table, Some(OTHER_TENANT)).await;
        assert!(own > 0 && others > 0, "{table}: seed rows of both tenants ({own}, {others})");
        assert_eq!(count(&mut app, table, Some(OTHER_TENANT)).await, 0, "{table}");
        assert_eq!(count(&mut app, table, None).await, own, "{table}");
        assert_eq!(count(&mut nobody, table, None).await, 0, "{table} with no tenant");
    }
    db.drop_db().await;
}

/// A company of `tenant` the tests may move and delete: nothing links to it.
async fn spare_company(pool: &PgPool, tenant: i64, abbr: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         SELECT $1, $2, $2, $2, \
                (SELECT id FROM country WHERE tenant_id = $1 AND code = 'US'), \
                (SELECT id FROM currency WHERE tenant_id = $1 AND code = 'USD') \
         RETURNING id",
    )
    .bind(tenant)
    .bind(abbr)
    .fetch_one(pool)
    .await
    .expect("add a company")
}

/// The name of company `id` of `tenant`, as the superuser sees it.
async fn company_name(pool: &PgPool, tenant: i64, id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT company_name FROM company WHERE tenant_id = $1 AND id = $2")
        .bind(tenant)
        .bind(id)
        .fetch_optional(pool)
        .await
        .expect("read the company")
}

#[tokio::test]
async fn the_application_writes_no_row_of_another_tenant() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let theirs = spare_company(&db.pool, OTHER_TENANT, "THEIRS").await;
    let ours = spare_company(&db.pool, TENANT, "OURS").await;
    let mut app = db.connect_as_app().await;

    // The application cannot see the other tenant's country and currency either, so it names
    // the ids the superuser reads.
    let (country, currency): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT id FROM country WHERE tenant_id = $1 AND code = 'US'), \
                (SELECT id FROM currency WHERE tenant_id = $1 AND code = 'USD')",
    )
    .bind(OTHER_TENANT)
    .fetch_one(&db.pool)
    .await
    .expect("read the other tenant's ids");
    let refused = sqlx::query(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         VALUES ($1, 'Sneaky', 'Sneaky', 'SN', $2, $3)",
    )
    .bind(OTHER_TENANT)
    .bind(country)
    .bind(currency)
    .execute(&mut app)
    .await
    .expect_err("an insert for another tenant is refused");
    assert_eq!(sqlstate(&refused).as_deref(), Some(INSUFFICIENT_PRIVILEGE));

    let updated = sqlx::query("UPDATE company SET company_name = 'Taken' WHERE id = $1")
        .bind(theirs)
        .execute(&mut app)
        .await
        .expect("an update of another tenant's row runs");
    assert_eq!(updated.rows_affected(), 0);
    assert_eq!(company_name(&db.pool, OTHER_TENANT, theirs).await.as_deref(), Some("THEIRS"));

    let deleted = sqlx::query("DELETE FROM company WHERE id = $1")
        .bind(theirs)
        .execute(&mut app)
        .await
        .expect("a delete of another tenant's row runs");
    assert_eq!(deleted.rows_affected(), 0);
    assert!(company_name(&db.pool, OTHER_TENANT, theirs).await.is_some());

    let moved = sqlx::query("UPDATE company SET tenant_id = $1 WHERE id = $2")
        .bind(OTHER_TENANT)
        .bind(ours)
        .execute(&mut app)
        .await
        .expect_err("moving a row to another tenant is refused");
    assert_eq!(sqlstate(&moved).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    assert_eq!(company_name(&db.pool, TENANT, ours).await.as_deref(), Some("OURS"));

    let mut nobody = db.connect_as_app_without_tenant().await;
    let homeless = sqlx::query(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
         VALUES ($1, 'Nobody', 'Nobody', 'NB', $2, $3)",
    )
    .bind(OTHER_TENANT)
    .bind(country)
    .bind(currency)
    .execute(&mut nobody)
    .await
    .expect_err("an insert with no tenant set is refused");
    assert_eq!(sqlstate(&homeless).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    db.drop_db().await;
}

#[tokio::test]
async fn each_guarded_function_refuses_any_tenant_but_the_transactions() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut app = db.connect_as_app().await;
    let mut nobody = db.connect_as_app_without_tenant().await;
    let mut superuser = connect_as_superuser(&db).await;
    for function in &GUARDED {
        let call = function.call;
        let refused = Some(INSUFFICIENT_PRIVILEGE.to_owned());
        assert_eq!(run_call(&mut app, call, Some(OTHER_TENANT)).await, refused, "{call}");
        assert_eq!(run_call(&mut nobody, call, Some(TENANT)).await, refused, "{call}");
        assert_eq!(run_call(&mut superuser, call, Some(TENANT)).await, refused, "{call}");
        let own = run_call(&mut app, call, Some(TENANT)).await;
        assert_ne!(own, refused, "{call} for the tenant the transaction acts for");
    }
    db.drop_db().await;
}

#[tokio::test]
async fn each_cross_tenant_function_refuses_while_a_tenant_is_set() {
    let db = seeded().await;
    let mut app = db.connect_as_app().await;
    let mut nobody = db.connect_as_app_without_tenant().await;
    for function in &CROSS_TENANT {
        let call = function.call;
        let with_tenant = run_call(&mut app, call, None).await;
        if function.refuses_a_tenant {
            assert_eq!(with_tenant.as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{call}");
        } else {
            assert_eq!(with_tenant, None, "{call} with a tenant");
        }
        assert_eq!(run_call(&mut nobody, call, None).await, None, "{call} with no tenant");
    }
    db.drop_db().await;
}

#[tokio::test]
async fn the_cross_tenant_functions_reach_every_tenant() {
    let db = seeded().await;
    let mut nobody = db.connect_as_app_without_tenant().await;
    let queued: Vec<(i64, String)> =
        sqlx::query_as("SELECT tenant_id, sha256 FROM attachment_sweep_next(100) ORDER BY 1")
            .fetch_all(&mut nobody)
            .await
            .expect("the sweep's next entries");
    let digest = QUEUED_DIGEST.to_owned();
    assert_eq!(queued, [(TENANT, digest.clone()), (OTHER_TENANT, digest)]);

    let any: bool = sqlx::query_scalar("SELECT change_feed_any_after(0, 0)")
        .fetch_one(&mut nobody)
        .await
        .expect("whether the feed has rows");
    assert!(any);

    sqlx::query("SELECT directory_delete_unfinished_sign_ins(100)")
        .execute(&mut nobody)
        .await
        .expect("delete the unfinished sign-ins");
    let left: Vec<(i64, String)> =
        sqlx::query_as("SELECT tenant_id, user_name::text FROM directory_sign_ins ORDER BY 1")
            .fetch_all(&db.pool)
            .await
            .expect("read the sign-ins under way");
    assert_eq!(left, [(TENANT, "seed".to_owned()), (OTHER_TENANT, "seed".to_owned())]);

    let names = [("Test tenant", Some(TENANT)), ("Other", Some(OTHER_TENANT)), ("None", None)];
    for (name, expected) in names {
        let id: Option<i64> = sqlx::query_scalar("SELECT tenant_id_by_name($1)")
            .bind(name)
            .fetch_one(&mut nobody)
            .await
            .expect("look the tenant up");
        assert_eq!(id, expected, "{name}");
    }
    db.drop_db().await;
}

/// The tenant `conn`'s current transaction (or its session) acts for.
async fn acting_for(conn: &mut PgConnection) -> Option<i64> {
    sqlx::query_scalar("SELECT current_tenant_id()")
        .fetch_one(&mut *conn)
        .await
        .expect("read the setting")
}

/// Makes the transaction `conn` is in act for `tenant` until it ends, as the server does.
async fn act_for_the_transaction(conn: &mut PgConnection, tenant: i64) {
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, true)")
        .bind(tenant)
        .execute(&mut *conn)
        .await
        .expect("act for the tenant in the transaction");
}

#[tokio::test]
async fn the_setting_ends_with_its_transaction() {
    let db = TestDb::new().await;
    add_other_tenant(&db).await;
    let mut conn = db.connect_as_app_without_tenant().await;
    for commit in [true, false] {
        let mut tx = conn.begin().await.expect("begin");
        act_for_the_transaction(&mut tx, TENANT).await;
        assert_eq!(acting_for(&mut tx).await, Some(TENANT));
        assert_eq!(count(&mut tx, "tenants", None).await, 1);
        if commit {
            tx.commit().await.expect("commit");
        } else {
            tx.rollback().await.expect("roll back");
        }
        assert_eq!(acting_for(&mut conn).await, None, "after the end (committed: {commit})");
        assert_eq!(count(&mut conn, "tenants", None).await, 0, "committed: {commit}");
    }

    act_for(&mut conn, TENANT).await;
    let mut tx = conn.begin().await.expect("begin");
    act_for_the_transaction(&mut tx, OTHER_TENANT).await;
    assert_eq!(acting_for(&mut tx).await, Some(OTHER_TENANT));
    tx.commit().await.expect("commit");
    assert_eq!(acting_for(&mut conn).await, Some(TENANT), "back to the session's tenant");
    act_for_none(&mut conn).await;
    assert_eq!(acting_for(&mut conn).await, None);
    db.drop_db().await;
}

#[tokio::test]
async fn a_statement_with_no_where_reaches_only_its_own_tenant() {
    let db = seeded().await;
    let mut superuser = connect_as_superuser(&db).await;
    let own = count(&mut superuser, "company", Some(TENANT)).await;
    let mut app = db.connect_as_app().await;
    assert_eq!(count(&mut app, "company", None).await, own);
    let names: Vec<String> = sqlx::query_scalar("SELECT name::text FROM company ORDER BY id")
        .fetch_all(&mut app)
        .await
        .expect("read every company");
    assert_eq!(names.len(), usize::try_from(own).expect("a count"));

    let updated = sqlx::query("UPDATE company SET company_name = company_name || ' (renamed)'")
        .execute(&mut app)
        .await
        .expect("update every company");
    assert_eq!(i64::try_from(updated.rows_affected()).expect("a count"), own);
    let renamed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company WHERE tenant_id = $1 AND company_name LIKE '% (renamed)'",
    )
    .bind(OTHER_TENANT)
    .fetch_one(&db.pool)
    .await
    .expect("count the other tenant's renamed companies");
    assert_eq!(renamed, 0);

    let deleted = sqlx::query("DELETE FROM user_permission")
        .execute(&mut app)
        .await
        .expect("delete every user permission");
    assert_eq!(deleted.rows_affected(), 1);
    assert_eq!(count(&mut superuser, "user_permission", Some(TENANT)).await, 0);
    assert_eq!(count(&mut superuser, "user_permission", Some(OTHER_TENANT)).await, 1);
    db.drop_db().await;
}
