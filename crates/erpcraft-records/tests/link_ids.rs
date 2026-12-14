// SPDX-License-Identifier: AGPL-3.0-only
//! Links by id (#77), against the migrated database, on the made-up `job` record type (a
//! required `company` link, an optional `currency` link, and rows that link to a company too):
//! a read gives each link's id next to its name (`_links`), and a write that sends them back
//! links to those records, even after the record it was read with was renamed and its old name
//! given to another. An id the stored record does not hold is used only under its current name,
//! and a write with names only works as before. Built only with `--features postgres-tests`.
//! Expected values are written by hand from the seeded rows (`support`'s header): companies
//! `Test Co` (`COMPANY`) and `Other Co` (`OTHER_COMPANY`).

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

#[path = "../../erpcraft-db/tests/common/mod.rs"]
mod common;
mod support;

use erpcraft_api::ErrorDetail;
use erpcraft_auth::Principal;
use erpcraft_records::{Key, Record, RecordError, RecordVersion, Records, Stored};
use serde_json::{Value, json};
use sqlx::PgConnection;

use common::{COMPANY, OTHER_COMPANY, OTHER_TENANT, TENANT, TestDb, add_other_tenant, usd_row};
use support::{
    add_job_tables, add_user, body, grant_system_manager, records, schema_with_jobs, scope,
};

/// A test's database with the job tables, a connection as the application role, a System
/// Manager who may do anything to jobs, and the operations over the schema with jobs.
struct Jobs {
    db: TestDb,
    conn: PgConnection,
    manager: Principal,
    records: Records,
}

impl Jobs {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let schema = schema_with_jobs();
        add_job_tables(&db, &schema).await;
        let mut conn = db.connect_as_app().await;
        let manager = add_user(&mut conn, TENANT, ("jobs@example.com", &["System Manager"])).await;
        grant_system_manager(&mut conn, TENANT, "job").await;
        Self { db, conn, manager, records: records(schema) }
    }

    /// Creates a job from `new` as the manager.
    async fn create(&mut self, new: Value) -> Result<Stored, RecordError> {
        self.records.create(&mut self.conn, scope(self.manager, "job"), body(new)).await
    }

    /// Reads the job named `name` as the manager.
    async fn read(&mut self, name: &str) -> Stored {
        let job = scope(self.manager, "job");
        self.records.read(&mut self.conn, job, Key::Name(name)).await.unwrap()
    }

    /// Replaces the job named `name` with `whole` as the manager, stating `version` if given.
    async fn replace(
        &mut self,
        (name, version): (&str, Option<&RecordVersion>),
        whole: Record,
    ) -> Result<Stored, RecordError> {
        let target = Key::Name(name).expecting(version);
        self.records.replace(&mut self.conn, scope(self.manager, "job"), (target, whole)).await
    }

    /// Renames company `id` to `name` as the manager.
    async fn rename_company(&mut self, id: i64, name: &str) {
        let company = scope(self.manager, "company");
        let patch = body(json!({"company_name": name}));
        self.records.update(&mut self.conn, company, (Key::Id(id), patch)).await.unwrap();
    }

    /// The company job `name` links to, as stored.
    async fn stored_company(&mut self, name: &str) -> i64 {
        sqlx::query_scalar("SELECT company FROM job WHERE name = $1")
            .bind(name)
            .fetch_one(&mut self.conn)
            .await
            .unwrap()
    }

    /// The company the first row of job `name` links to, as stored.
    async fn stored_row_company(&mut self, name: &str) -> Option<i64> {
        sqlx::query_scalar(
            "SELECT l.company FROM job__lines AS l JOIN job AS j ON j.id = l.parent \
              WHERE j.name = $1 ORDER BY l.idx LIMIT 1",
        )
        .bind(name)
        .fetch_one(&mut self.conn)
        .await
        .unwrap()
    }

    async fn finish(self) {
        drop(self.conn);
        self.db.drop_db().await;
    }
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

/// The detail of a link `field` to a company the caller can't have, written out by hand.
fn names_no_company(field: &str) -> ErrorDetail {
    ErrorDetail { field: field.to_owned(), issue: "names no `company` record".to_owned() }
}

#[tokio::test]
async fn a_read_gives_each_links_id_and_name_in_the_record_and_its_rows() {
    let mut jobs = Jobs::new().await;
    let new = json!({
        "job_name": "Brackets", "company": "Test Co",
        "lines": [{"company": "Other Co", "qty": 1}, {"qty": 2}]
    });
    jobs.create(new).await.unwrap();
    let read = jobs.read("Brackets").await.record;
    let links = json!({"company": entry(COMPANY, "Test Co"), "currency": null});
    assert_eq!(read.get("_links"), Some(&links));
    let rows = read.get("lines").and_then(Value::as_array).unwrap();
    let row_links: Vec<&Value> = rows.iter().map(|row| &row["_links"]).collect();
    let linked = json!({"company": entry(OTHER_COMPANY, "Other Co")});
    let empty = json!({"company": null});
    assert_eq!(row_links, [&linked, &empty]);
    jobs.finish().await;
}

#[tokio::test]
async fn a_write_by_id_links_to_that_record() {
    let mut jobs = Jobs::new().await;
    let new = json!({
        "job_name": "Brackets", "company": "Other Co",
        "_links": {"company": entry(OTHER_COMPANY, "Other Co")}
    });
    let created = jobs.create(new).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, OTHER_COMPANY);
    let links = json!({"company": entry(OTHER_COMPANY, "Other Co"), "currency": null});
    assert_eq!(created.record.get("_links"), Some(&links));
    jobs.finish().await;
}

#[tokio::test]
async fn a_saved_body_sent_back_after_a_rename_links_to_the_record_it_was_read_with() {
    let mut jobs = Jobs::new().await;
    jobs.create(json!({"job_name": "Brackets", "company": "Test Co"})).await.unwrap();
    let saved = jobs.read("Brackets").await;
    // Test Co is renamed, and its old name given to Other Co.
    jobs.rename_company(COMPANY, "Old Test Co").await;
    jobs.rename_company(OTHER_COMPANY, "Test Co").await;
    let written = jobs.replace(("Brackets", Some(&saved.version)), saved.record).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, COMPANY);
    assert_eq!(written.record.get("company"), Some(&json!("Old Test Co")));
    jobs.finish().await;
}

#[tokio::test]
async fn a_saved_row_sent_back_after_a_rename_links_to_the_record_it_was_read_with() {
    let mut jobs = Jobs::new().await;
    let new = json!({"job_name": "Brackets", "company": "Other Co",
                     "lines": [{"company": "Test Co", "qty": 1}]});
    jobs.create(new).await.unwrap();
    let saved = jobs.read("Brackets").await;
    jobs.rename_company(COMPANY, "Old Test Co").await;
    jobs.rename_company(OTHER_COMPANY, "Test Co").await;
    jobs.replace(("Brackets", Some(&saved.version)), saved.record).await.unwrap();
    assert_eq!(jobs.stored_row_company("Brackets").await, Some(COMPANY));
    jobs.finish().await;
}

#[tokio::test]
async fn a_linked_records_rename_leaves_the_version_of_the_records_linking_to_it() {
    let mut jobs = Jobs::new().await;
    let created = jobs.create(json!({"job_name": "Brackets", "company": "Test Co"})).await.unwrap();
    jobs.rename_company(COMPANY, "Old Test Co").await;
    let read = jobs.read("Brackets").await;
    assert_eq!(read.version, created.version);
    assert_eq!(read.record.get("company"), Some(&json!("Old Test Co")));
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_the_record_holds_wins_without_a_name_after_a_rename() {
    let mut jobs = Jobs::new().await;
    jobs.create(json!({"job_name": "Brackets", "company": "Test Co"})).await.unwrap();
    jobs.rename_company(COMPANY, "Old Test Co").await;
    jobs.rename_company(OTHER_COMPANY, "Test Co").await;
    let whole = body(json!({
        "job_name": "Brackets", "company": "Test Co", "_links": {"company": {"id": COMPANY}}
    }));
    let written = jobs.replace(("Brackets", None), whole).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, COMPANY);
    assert_eq!(written.record.get("company"), Some(&json!("Old Test Co")));
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_the_record_does_not_hold_under_another_name_is_ignored() {
    let mut jobs = Jobs::new().await;
    // The caller names Test Co and tries Other Co's id: it learns nothing about that id.
    let new = json!({
        "job_name": "Brackets", "company": "Test Co", "_links": {"company": {"id": OTHER_COMPANY}}
    });
    let created = jobs.create(new).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, COMPANY);
    assert_eq!(created.record.get("company"), Some(&json!("Test Co")));
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_tried_in_a_row_is_ignored_and_its_records_name_not_shown() {
    let mut jobs = Jobs::new().await;
    let new = json!({
        "job_name": "Brackets", "company": "Test Co",
        "lines": [{"company": "Test Co", "qty": 1, "_links": {"company": {"id": OTHER_COMPANY}}}]
    });
    let created = jobs.create(new).await.unwrap();
    assert_eq!(jobs.stored_row_company("Brackets").await, Some(COMPANY));
    let row = &created.record["lines"][0];
    assert_eq!(row["company"], json!("Test Co"));
    assert_eq!(row["_links"], json!({"company": entry(COMPANY, "Test Co")}));
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_read_under_another_name_gives_way_to_the_fields_name() {
    let mut jobs = Jobs::new().await;
    jobs.create(json!({"job_name": "Brackets", "company": "Test Co"})).await.unwrap();
    let mut edited = jobs.read("Brackets").await.record;
    // The field is changed and the rest sent back as read, `_links` included.
    edited.insert("company".to_owned(), json!("Other Co"));
    jobs.replace(("Brackets", None), edited).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, OTHER_COMPANY);
    jobs.finish().await;
}

#[tokio::test]
async fn an_unknown_id_answers_as_its_name_alone_would() {
    let mut jobs = Jobs::new().await;
    // With a name the tenant has: linked by the name, the id ignored.
    let known_name = json!({
        "job_name": "Brackets", "company": "Test Co", "_links": {"company": {"id": 999_999}}
    });
    jobs.create(known_name).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, COMPANY);
    // With a name it has not: refused exactly as the name alone is.
    let unknown = json!({
        "job_name": "Hinges", "company": "Nobody Inc", "_links": {"company": {"id": 999_999}}
    });
    let by_id = invalid_details(jobs.create(unknown).await);
    let unknown_name = json!({"job_name": "Hinges", "company": "Nobody Inc"});
    let by_name = invalid_details(jobs.create(unknown_name).await);
    assert_eq!(by_id, [names_no_company("company")]);
    assert_eq!(by_id, by_name);
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_in_another_tenant_is_never_linked() {
    let mut jobs = Jobs::new().await;
    add_other_tenant(&jobs.db).await;
    let foreign_usd = usd_row(&jobs.db.pool, OTHER_TENANT).await;
    let own_usd = usd_row(&jobs.db.pool, TENANT).await;
    let new = json!({
        "job_name": "Brackets", "company": "Test Co", "currency": "USD",
        "_links": {"currency": entry(foreign_usd, "USD")}
    });
    // The other tenant's id is ignored: the name is looked up in the caller's own tenant.
    let created = jobs.create(new).await.unwrap();
    assert_eq!(created.record["_links"]["currency"], entry(own_usd, "USD"));
    jobs.finish().await;
}

#[tokio::test]
async fn an_id_the_user_permissions_refuse_is_refused_as_an_unknown_name_is() {
    let mut jobs = Jobs::new().await;
    let held = add_user(&mut jobs.conn, TENANT, ("held@example.com", &["System Manager"])).await;
    // The user may link to Test Co only.
    sqlx::query(
        "INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
         VALUES ($1, 'held-test-co', $2, 'company', $3)",
    )
    .bind(TENANT)
    .bind(held.user_id.0)
    .bind(COMPANY)
    .execute(&mut jobs.conn)
    .await
    .unwrap();
    let new = json!({
        "job_name": "Brackets", "company": "Other Co",
        "_links": {"company": entry(OTHER_COMPANY, "Other Co")}
    });
    let refused = jobs.records.create(&mut jobs.conn, scope(held, "job"), body(new)).await;
    assert_eq!(invalid_details(refused), [names_no_company("company")]);
    jobs.finish().await;
}

#[tokio::test]
async fn an_unknown_name_in_a_row_is_refused_naming_the_row_whatever_id_it_carries() {
    let mut jobs = Jobs::new().await;
    let new = json!({
        "job_name": "Brackets", "company": "Test Co",
        "lines": [{"company": "Nobody Inc", "qty": 1, "_links": {"company": {"id": COMPANY}}}]
    });
    let details = invalid_details(jobs.create(new).await);
    assert_eq!(details, [names_no_company("lines[0].company")]);
    jobs.finish().await;
}

#[tokio::test]
async fn a_write_with_names_only_links_by_name_as_before() {
    let mut jobs = Jobs::new().await;
    let new = json!({"job_name": "Brackets", "company": "Other Co",
                     "lines": [{"company": "Test Co", "qty": 1}]});
    jobs.create(new).await.unwrap();
    assert_eq!(jobs.stored_company("Brackets").await, OTHER_COMPANY);
    assert_eq!(jobs.stored_row_company("Brackets").await, Some(COMPANY));
    jobs.finish().await;
}
