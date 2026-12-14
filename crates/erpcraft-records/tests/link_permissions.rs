// SPDX-License-Identifier: AGPL-3.0-only
//! User permissions and the links of child rows (#89), against the migrated database, on the
//! made-up `job` record type (a required `company` link, an optional `currency` link, and rows
//! that link to a company too): a row's link to a record the caller's user permissions refuse is
//! refused exactly as one naming no record, by name and by id, on a create, a replace and an
//! update; the record's own refused links and its rows' come back together, the record's first;
//! a link the user permissions allow is written, and a user they do not restrict on companies
//! in jobs is unaffected. Built only with `--features postgres-tests`.
//! Expected values are written by hand from the seeded rows (`support`'s header): companies
//! `Test Co` (`COMPANY`) and `Other Co` (`OTHER_COMPANY`).

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_api::ErrorDetail;
use erpcraft_auth::Principal;
use erpcraft_records::{Key, RecordError, Records, Stored};
use serde_json::{Value, json};
use sqlx::PgConnection;

use common::{COMPANY, OTHER_COMPANY, TENANT, TestDb};
use support::{
    add_job_tables, add_user, body, grant_system_manager, records, schema_with_jobs, scope,
};

/// An id no company has.
const NO_COMPANY: i64 = 999_999;

/// A test's database with the job tables, a connection as the application role, the operations
/// over the schema with jobs, and two System Managers who may do anything to jobs.
struct Jobs {
    db: TestDb,
    conn: PgConnection,
    /// Has no user permissions.
    manager: Principal,
    /// Their user permissions allow the company `Test Co` only.
    held: Principal,
    records: Records,
}

impl Jobs {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let schema = schema_with_jobs();
        add_job_tables(&db, &schema).await;
        let mut conn = db.connect_as_app().await;
        let manager = add_user(&mut conn, TENANT, ("jobs@example.com", &["System Manager"])).await;
        let held = add_user(&mut conn, TENANT, ("held@example.com", &["System Manager"])).await;
        grant_system_manager(&mut conn, TENANT, "job").await;
        allow_company(&mut conn, held, (COMPANY, None)).await;
        Self { db, conn, manager, held, records: records(schema) }
    }

    /// Creates a job from `new` as `who`.
    async fn create(&mut self, who: Principal, new: Value) -> Result<Stored, RecordError> {
        self.records.create(&mut self.conn, scope(who, "job"), body(new)).await
    }

    /// The companies the rows of job `name` link to, as stored, in row order.
    async fn stored_row_companies(&mut self, name: &str) -> Vec<Option<i64>> {
        sqlx::query_scalar(
            "SELECT l.company FROM job__lines AS l JOIN job AS j ON j.id = l.parent \
              WHERE j.name = $1 ORDER BY l.idx",
        )
        .bind(name)
        .fetch_all(&mut self.conn)
        .await
        .unwrap()
    }

    async fn finish(self) {
        drop(self.conn);
        self.db.drop_db().await;
    }
}

/// Restricts `user` to company `company`: everywhere a company appears, or (`only_on`) only on
/// that record type.
async fn allow_company(
    conn: &mut PgConnection,
    user: Principal,
    (company, only_on): (i64, Option<&str>),
) {
    sqlx::query(
        "INSERT INTO user_permission \
           (tenant_id, name, \"user\", allow, for_value, apply_to_all_doctypes, applicable_for) \
         VALUES ($1, $2, $3, 'company', $4, $5::text IS NULL, $5)",
    )
    .bind(TENANT)
    .bind(format!("only-{}", user.user_id.0))
    .bind(user.user_id.0)
    .bind(company)
    .bind(only_on)
    .execute(&mut *conn)
    .await
    .unwrap();
}

/// A job `Brackets` of `company` with the rows `lines`.
fn job(company: &str, lines: Value) -> Value {
    json!({"job_name": "Brackets", "company": company, "lines": lines})
}

/// The entry of a link to record `id` named `name`, as a read gives it.
fn entry(id: i64, name: &str) -> Value {
    json!({"id": id, "name": name})
}

/// The details of the refusal `refused` holds, which must be `Invalid`.
fn invalid_details(refused: Result<Stored, RecordError>) -> Vec<ErrorDetail> {
    match refused {
        Err(RecordError::Invalid(details)) => details,
        other => panic!("not refused as invalid: {other:?}"),
    }
}

/// The detail of a link at `path` to a record of `target` the caller can't have, written out by
/// hand.
fn names_no(target: &str, path: &str) -> ErrorDetail {
    ErrorDetail { field: path.to_owned(), issue: format!("names no `{target}` record") }
}

#[tokio::test]
async fn a_row_link_the_user_permissions_refuse_is_refused_as_one_naming_no_record() {
    let mut jobs = Jobs::new().await;
    let held = jobs.held;
    let other = json!([{"company": "Test Co", "qty": 1}, {"company": "Other Co", "qty": 2}]);
    let refused = invalid_details(jobs.create(held, job("Test Co", other)).await);
    let nobody = json!([{"company": "Test Co", "qty": 1}, {"company": "Nobody Inc", "qty": 2}]);
    let missing = invalid_details(jobs.create(held, job("Test Co", nobody)).await);
    assert_eq!(refused, [names_no("company", "lines[1].company")]);
    assert_eq!(refused, missing);
    assert_eq!(jobs.db.count("job").await, 0);
    jobs.finish().await;
}

#[tokio::test]
async fn a_row_link_by_id_the_user_permissions_refuse_is_refused_the_same_way() {
    let mut jobs = Jobs::new().await;
    let held = jobs.held;
    let other = json!([{
        "company": "Other Co", "qty": 1,
        "_links": {"company": entry(OTHER_COMPANY, "Other Co")}
    }]);
    let refused = invalid_details(jobs.create(held, job("Test Co", other)).await);
    let nobody = json!([{
        "company": "Nobody Inc", "qty": 1,
        "_links": {"company": entry(NO_COMPANY, "Nobody Inc")}
    }]);
    let missing = invalid_details(jobs.create(held, job("Test Co", nobody)).await);
    assert_eq!(refused, [names_no("company", "lines[0].company")]);
    assert_eq!(refused, missing);
    jobs.finish().await;
}

#[tokio::test]
async fn a_row_link_the_user_permissions_allow_is_written() {
    let mut jobs = Jobs::new().await;
    let held = jobs.held;
    let lines = json!([
        {"company": "Test Co", "qty": 1},
        {"qty": 2},
        {"company": "Test Co", "qty": 3, "_links": {"company": entry(COMPANY, "Test Co")}}
    ]);
    jobs.create(held, job("Test Co", lines)).await.unwrap();
    assert_eq!(jobs.stored_row_companies("Brackets").await, [Some(COMPANY), None, Some(COMPANY)]);
    jobs.finish().await;
}

#[tokio::test]
async fn refused_links_of_the_record_and_of_its_rows_come_back_together_in_order() {
    let mut jobs = Jobs::new().await;
    let held = jobs.held;
    // Of the record: a company refused and a currency that does not exist. Of the rows: one
    // allowed, one that does not exist, one refused.
    let new = json!({
        "job_name": "Brackets", "company": "Other Co", "currency": "No Such Currency",
        "lines": [
            {"company": "Test Co", "qty": 1},
            {"company": "Nobody Inc", "qty": 2},
            {"company": "Other Co", "qty": 3}
        ]
    });
    let details = invalid_details(jobs.create(held, new).await);
    let expected = [
        names_no("company", "company"),
        names_no("currency", "currency"),
        names_no("company", "lines[1].company"),
        names_no("company", "lines[2].company"),
    ];
    assert_eq!(details, expected);
    jobs.finish().await;
}

#[tokio::test]
async fn a_replace_and_an_update_refuse_a_row_link_as_a_create_does() {
    let mut jobs = Jobs::new().await;
    let (manager, held) = (jobs.manager, jobs.held);
    let stored = json!([{"company": "Test Co", "qty": 1}]);
    jobs.create(manager, job("Test Co", stored)).await.unwrap();
    let lines = json!([{"company": "Other Co", "qty": 1}]);
    let whole = body(job("Test Co", lines.clone()));
    let key = Key::Name("Brackets");
    let replaced = jobs.records.replace(&mut jobs.conn, scope(held, "job"), (key, whole)).await;
    let patch = body(json!({"lines": lines}));
    let updated = jobs.records.update(&mut jobs.conn, scope(held, "job"), (key, patch)).await;
    let expected = [names_no("company", "lines[0].company")];
    assert_eq!(invalid_details(replaced), expected);
    assert_eq!(invalid_details(updated), expected);
    // Nothing was written: the row still links to Test Co.
    assert_eq!(jobs.stored_row_companies("Brackets").await, [Some(COMPANY)]);
    jobs.finish().await;
}

#[tokio::test]
async fn a_row_link_the_stored_record_holds_is_left_alone() {
    let mut jobs = Jobs::new().await;
    let (manager, held) = (jobs.manager, jobs.held);
    // Written by a user the user permissions do not restrict.
    let stored = json!([{"company": "Other Co", "qty": 1}]);
    jobs.create(manager, job("Test Co", stored)).await.unwrap();
    let key = Key::Name("Brackets");
    // The record sent back as read, its row's link by the id it holds.
    let read = jobs.records.read(&mut jobs.conn, scope(held, "job"), key).await.unwrap().record;
    let replaced = jobs.records.replace(&mut jobs.conn, scope(held, "job"), (key, read)).await;
    // A change of another field: the row's link is looked up again by its stored name.
    let patch = body(json!({"due": "2027-01-15"}));
    let updated = jobs.records.update(&mut jobs.conn, scope(held, "job"), (key, patch)).await;
    replaced.unwrap();
    assert_eq!(updated.unwrap().record.get("due"), Some(&json!("2027-01-15")));
    assert_eq!(jobs.stored_row_companies("Brackets").await, [Some(OTHER_COMPANY)]);
    // The same link in a new record is one the user adds: refused.
    let new = json!({
        "job_name": "Hinges", "company": "Test Co",
        "lines": [{"company": "Other Co", "qty": 1}]
    });
    let added = jobs.create(held, new).await;
    assert_eq!(invalid_details(added), [names_no("company", "lines[0].company")]);
    jobs.finish().await;
}

#[tokio::test]
async fn a_user_not_restricted_on_companies_in_jobs_links_rows_to_any_company() {
    let mut jobs = Jobs::new().await;
    let manager = jobs.manager;
    let lines = json!([{"company": "Other Co", "qty": 1}, {"company": "Test Co", "qty": 2}]);
    jobs.create(manager, job("Test Co", lines)).await.unwrap();
    let both = [Some(OTHER_COMPANY), Some(COMPANY)];
    assert_eq!(jobs.stored_row_companies("Brackets").await, both);
    // A restriction that applies on company records only says nothing about a job's rows.
    let elsewhere =
        add_user(&mut jobs.conn, TENANT, ("elsewhere@example.com", &["System Manager"])).await;
    allow_company(&mut jobs.conn, elsewhere, (COMPANY, Some("company"))).await;
    let new = json!({
        "job_name": "Hinges", "company": "Other Co",
        "lines": [{"company": "Other Co", "qty": 1}]
    });
    jobs.create(elsewhere, new).await.unwrap();
    assert_eq!(jobs.stored_row_companies("Hinges").await, [Some(OTHER_COMPANY)]);
    jobs.finish().await;
}
