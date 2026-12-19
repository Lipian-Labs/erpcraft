// SPDX-License-Identifier: AGPL-3.0-only
//! The tables of a database as Postgres's catalogue describes them, for the tests that compare
//! what the migrations build with what `erpcraft-meta` generates (`schema_drift`, `alter_apply`).
//!
//! A [`Catalogue`] is one line per fact, so two of them compare as sets and a difference prints
//! as the lines only one side has:
//!
//! - every column with its type, length, nullability, default and identity
//!   (`information_schema.columns`);
//! - every primary key, unique key, check and foreign key by name and definition
//!   (`pg_get_constraintdef`);
//! - every index by name and definition (`pg_indexes`);
//! - whether each table has row-level security enabled and forced (`pg_class`), and every policy
//!   with its commands, roles and both expressions (`pg_policies`);
//! - with [`Catalogue::read_with_triggers`] only, every trigger written in SQL by name and
//!   definition (`pg_get_triggerdef`), such as the one that deletes a record's attachments.
//!
//! Column order is left out on purpose: Postgres appends a new column at the end and cannot move
//! one, so a field added between two others ends in another position after `ALTER TABLE` than in
//! a fresh `CREATE TABLE`, and nothing reads columns by position. Privileges and owners are left
//! out too: `create_tables` generates neither (the migrations grant by hand).
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use std::collections::BTreeSet;

use sqlx::{AssertSqlSafe, PgPool};

/// The least `create_tables` needs before it runs: the table every standalone table's
/// `tenant_id` references (`erpcraft_meta::TENANTS_TABLE`), left out of every comparison, the
/// function every table's policy calls (`erpcraft_meta::CURRENT_TENANT_FUNCTION`), as
/// `20261227090000_tenant_isolation.sql` creates it, and a stand-in for the trigger function
/// every table that takes attachments calls (`erpcraft_meta::ATTACHMENT_DELETE_TRIGGER`), which
/// `20261215100000_attachments.sql` creates: these databases have no attachment table, so the
/// stand-in does nothing.
pub const MINIMAL_TENANTS: &str = "CREATE TABLE \"tenants\" (\"id\" BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY);\n\
     CREATE FUNCTION current_tenant_id() RETURNS bigint LANGUAGE sql STABLE PARALLEL SAFE \
     AS $$ SELECT nullif(pg_catalog.current_setting('erpcraft.tenant_id', true), '')::bigint $$;\n\
     CREATE FUNCTION attachment_delete_with_record() RETURNS trigger LANGUAGE plpgsql \
     AS $$ BEGIN RETURN NULL; END $$;";

/// Every table of the current schema but `tenants`, sorted.
const RECORD_TABLES: &str = "SELECT table_name::text FROM information_schema.tables \
     WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' \
       AND table_name <> 'tenants' \
     ORDER BY 1";

const COLUMNS: &str = "SELECT format('column %s.%s %s(%s) nullable=%s default=%s identity=%s', \
       table_name, column_name, udt_name, coalesce(character_maximum_length::text, '-'), \
       is_nullable, coalesce(column_default::text, '-'), coalesce(identity_generation::text, '-')) \
     FROM information_schema.columns \
     WHERE table_schema = current_schema() AND table_name::text = ANY($1)";

const CONSTRAINTS: &str = "SELECT format('constraint %s.%s %s', rel.relname, con.conname, \
       pg_get_constraintdef(con.oid)) \
     FROM pg_constraint AS con JOIN pg_class AS rel ON rel.oid = con.conrelid \
     WHERE rel.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema()) \
       AND rel.relname::text = ANY($1) AND con.contype IN ('p', 'u', 'c', 'f')";

const INDEXES: &str = "SELECT format('index %s.%s %s', tablename, indexname, indexdef) \
     FROM pg_indexes WHERE schemaname = current_schema() AND tablename::text = ANY($1)";

const ROW_SECURITY: &str = "SELECT format('row security %s enabled=%s forced=%s', \
       relname, relrowsecurity, relforcerowsecurity) \
     FROM pg_class \
     WHERE relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema()) \
       AND relname::text = ANY($1)";

const POLICIES: &str = "SELECT format('policy %s.%s %s %s roles=%s using=%s check=%s', \
       tablename, policyname, cmd, permissive, roles::text, coalesce(qual, '-'), \
       coalesce(with_check, '-')) \
     FROM pg_policies WHERE schemaname = current_schema() AND tablename::text = ANY($1)";

/// Triggers written in SQL, not the ones Postgres makes for a foreign key (`tgisinternal`).
const TRIGGERS: &str = "SELECT format('trigger %s.%s %s', rel.relname, trg.tgname, \
       pg_get_triggerdef(trg.oid)) \
     FROM pg_trigger AS trg JOIN pg_class AS rel ON rel.oid = trg.tgrelid \
     WHERE rel.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema()) \
       AND rel.relname::text = ANY($1) AND NOT trg.tgisinternal";

/// Every table of the current schema but `tenants`, sorted.
pub async fn record_tables(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(RECORD_TABLES).fetch_all(pool).await.expect("list the tables")
}

/// Runs `sql` (built by the test from generated DDL) in one go.
pub async fn run(pool: &PgPool, sql: String) {
    sqlx::raw_sql(AssertSqlSafe(sql.clone()))
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("run the SQL: {error}\n{sql}"));
}

/// The columns, constraints and indexes of some tables.
#[derive(Debug, PartialEq, Eq)]
pub struct Catalogue(BTreeSet<String>);

impl Catalogue {
    /// What the catalogue of the database behind `pool` says about `tables`: columns,
    /// constraints, indexes, row-level security and policies.
    pub async fn read(pool: &PgPool, tables: &[String]) -> Self {
        Self::read_queries(pool, tables, &[COLUMNS, CONSTRAINTS, INDEXES, ROW_SECURITY, POLICIES])
            .await
    }

    /// [`Catalogue::read`] and the triggers on `tables` (by name and `pg_get_triggerdef`), for
    /// comparisons where both sides are generated (`alter_apply`). `schema_drift` leaves them
    /// out: the migrations add triggers of their own to record tables, which it would have to
    /// list as expected differences.
    pub async fn read_with_triggers(pool: &PgPool, tables: &[String]) -> Self {
        let queries = [COLUMNS, CONSTRAINTS, INDEXES, ROW_SECURITY, POLICIES, TRIGGERS];
        Self::read_queries(pool, tables, &queries).await
    }

    async fn read_queries(pool: &PgPool, tables: &[String], queries: &[&'static str]) -> Self {
        let mut lines = BTreeSet::new();
        for &query in queries {
            let rows: Vec<String> = sqlx::query_scalar(query)
                .bind(tables)
                .fetch_all(pool)
                .await
                .expect("read the catalogue");
            lines.extend(rows);
        }
        Self(lines)
    }

    /// Takes out the constraint `name` of `table` and the index behind it, if any; `true` if the
    /// constraint was there.
    pub fn remove_constraint(&mut self, table: &str, name: &str) -> bool {
        let constraint = format!("constraint {table}.{name} ");
        let index = format!("index {table}.{name} ");
        let before = self.0.len();
        self.0.retain(|line| !line.starts_with(&constraint));
        let found = self.0.len() < before;
        self.0.retain(|line| !line.starts_with(&index));
        found
    }

    /// Takes the default off the column `column` of `table`, so a default a migration sets by hand
    /// compares equal to a generated column without one; `true` if the column had a default.
    pub fn remove_default(&mut self, table: &str, column: &str) -> bool {
        let prefix = format!("column {table}.{column} ");
        let Some(line) = self.0.iter().find(|line| line.starts_with(&prefix)).cloned() else {
            return false;
        };
        let (Some(start), Some(end)) = (line.find(" default="), line.rfind(" identity=")) else {
            return false;
        };
        let without = format!("{} default=-{}", &line[..start], &line[end..]);
        if without == line {
            return false;
        }
        self.0.remove(&line);
        self.0.insert(without);
        true
    }

    /// The lines only this catalogue has.
    fn lines_missing_from<'a>(&'a self, other: &'a Self) -> Vec<&'a str> {
        self.0.difference(&other.0).map(String::as_str).collect()
    }
}

/// Fails with every line only one side has, under the names given for the two sides.
pub fn assert_same((left_name, left): (&str, &Catalogue), (right_name, right): (&str, &Catalogue)) {
    assert!(!left.0.is_empty(), "the catalogue {left_name} is empty");
    if left == right {
        return;
    }
    let only_left = left.lines_missing_from(right).join("\n  ");
    let only_right = right.lines_missing_from(left).join("\n  ");
    panic!(
        "the tables differ.\nonly {left_name}:\n  {only_left}\nonly {right_name}:\n  {only_right}"
    );
}
