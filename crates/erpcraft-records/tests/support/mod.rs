// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by this crate's Postgres tests (`records`, `child_rows`, `link_ids`,
//! `link_permissions`, `series_names`, `versions`): users with roles, scopes, bodies as JSON,
//! the audit rows a record has, and a made-up `job` record type with its tables. The databases
//! themselves come from `erpcraft-db`'s test helpers (`common`), included by path, so every
//! test migrates a database of its own: one tenant (`TENANT`) with its ISO currencies and
//! countries, and two companies, `Test Co` (`TC`) and `Other Co` (`OC`), in the United States
//! with the US dollar.
// Each test binary uses only part of it.
#![allow(dead_code)]

use std::sync::Arc;

use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_meta::{AlterOptions, Field, NamingRule, RecordType, Schema, alter_tables};
use erpcraft_records::{Record, Records, Scope};
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgConnection};

use super::common::TestDb;

/// The United States as the tenant's country record is named (ISO 3166-1's English short name).
pub const UNITED_STATES: &str = "United States of America (the)";

/// The platform's record types.
pub fn platform() -> Schema {
    erpcraft_core::platform_schema().expect("the platform schema is accepted")
}

/// The operations over `schema`.
pub fn records(schema: Schema) -> Records {
    Records::new(Arc::new(schema))
}

/// `value`, a JSON object, as a record body.
pub fn body(value: Value) -> Record {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// `principal` asking about `record_type`.
pub fn scope(principal: Principal, record_type: &str) -> Scope<'_> {
    Scope { principal, agent: None, record_type }
}

/// Makes a user of `tenant` with the roles named, and returns who they are.
pub async fn add_user(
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

/// Gives the System Manager of `tenant` every right on `record_type` (read, write, create,
/// delete), for record types whose defaults give it none.
pub async fn grant_system_manager(conn: &mut PgConnection, tenant: i64, record_type: &str) {
    sqlx::query(
        "INSERT INTO permission_rule \
           (tenant_id, name, \"role\", record_type, \"read\", \"write\", \"create\", \"delete\") \
         SELECT $1, 'test-' || $2::text, id, $2::text, true, true, true, true \
           FROM \"role\" WHERE tenant_id = $1 AND role_name = 'System Manager'",
    )
    .bind(tenant)
    .bind(record_type)
    .execute(&mut *conn)
    .await
    .expect("add the rule");
}

/// The operations of the audit rows of record `record_id` of `record_type`, oldest first.
pub async fn audit_operations(
    conn: &mut PgConnection,
    (tenant, record_type, record_id): (i64, &str, i64),
) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT operation::text FROM audit_log \
          WHERE tenant_id = $1 AND record_type = $2 AND record_id = $3 ORDER BY id",
    )
    .bind(tenant)
    .bind(record_type)
    .bind(record_id)
    .fetch_all(&mut *conn)
    .await
    .expect("read the audit rows")
}

/// The platform's record types and the made-up `job` with its `job_line` rows.
pub fn schema_with_jobs() -> Schema {
    let line = RecordType::child("job_line", "Job Line").section(
        None,
        vec![Field::link("company", "Company", "company"), Field::int("qty", "Qty").required()],
    );
    let job =
        RecordType::standalone("job", "Job", NamingRule::Field { field: "job_name".to_owned() })
            .section(
                None,
                vec![
                    Field::data("job_name", "Job Name").required().unique(),
                    Field::link("company", "Company", "company").required(),
                    Field::link("currency", "Currency", "currency"),
                    Field::currency("amount", "Amount", "currency"),
                    Field::date("due", "Due"),
                    Field::table("lines", "Lines", "job_line"),
                ],
            );
    let mut record_types = platform().record_types().to_vec();
    record_types.extend([line, job]);
    Schema::new(record_types).expect("the schema with jobs is accepted")
}

/// Adds the job tables to the test database, as a migration would, and lets the application
/// role use them.
pub async fn add_job_tables(db: &TestDb, schema: &Schema) {
    let ddl = alter_tables(&platform(), schema, &AlterOptions::new()).expect("the migration");
    let grant = "GRANT SELECT, INSERT, UPDATE, DELETE ON job, job__lines TO erpcraft_app";
    sqlx::raw_sql(AssertSqlSafe(format!("{ddl}\n{grant};")))
        .execute(&db.pool)
        .await
        .expect("create the job tables");
}
