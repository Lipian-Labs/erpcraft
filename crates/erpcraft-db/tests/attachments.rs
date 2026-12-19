// SPDX-License-Identifier: AGPL-3.0-only
//! Attachments against the migrated database (#64): erpcraft-files' service run as the
//! application role over a local content store in a temporary folder. Upload then download, the
//! refusals (a user who may not read or write the record, an oversized or disallowed file),
//! tenants kept apart, what happens when a record is deleted, the triggers that stand in for a
//! foreign key, the checks on stored rows, and the application role's grants. Built only with
//! `--features postgres-tests`.
//!
//! The tests live here, not in erpcraft-files, because they need this crate's migrated test
//! databases (`common`), as `roles_permissions.rs` does for erpcraft-permissions.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::path::Path;

use bytes::Bytes;
use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_core::permissions::Refusal;
use erpcraft_files::checks::{CheckError, FileKind, UploadLimits};
use erpcraft_files::{
    Attachment, AttachmentService, ContentKey, ContentStore, FileError, ObjectContentStore,
    RecordRef, Sha256Digest, Upload,
};
use erpcraft_meta::{ATTACHMENT_DELETE_TRIGGER, Schema};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection};
use tempfile::TempDir;

use common::{
    APP_ROLE, CHECK_VIOLATION, COMPANY, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE,
    OTHER_COMPANY, SYNC_IDS, TENANT, TestDb, sqlstate,
};

/// A second tenant, made by the test that needs one.
const OTHER_TENANT: i64 = 2;

/// A small PDF: what `infer` recognises as one.
const PDF: &[u8] = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\ntrailer\n%%EOF\n";

/// Another, different PDF.
const OTHER_PDF: &[u8] = b"%PDF-1.4\n% a second drawing\n%%EOF\n";

fn schema() -> Schema {
    erpcraft_core::platform_schema().expect("the platform schema is accepted")
}

/// A migrated database, a pool acting as the application role, a content store in a temporary
/// folder, and the service over them with the default limits.
struct Fixture {
    db: TestDb,
    app_pool: PgPool,
    folder: TempDir,
    store: ObjectContentStore,
    files: AttachmentService<ObjectContentStore>,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let app_pool = PgPoolOptions::new()
            .max_connections(2)
            .after_connect(|conn, _meta| {
                Box::pin(async move {
                    conn.execute(AssertSqlSafe(format!("SET ROLE {APP_ROLE}"))).await?;
                    Ok(())
                })
            })
            .connect_with(db.admin.clone().database(&db.name))
            .await
            .expect("connect as the application role");
        let folder = tempfile::tempdir().expect("make the store's folder");
        let store = ObjectContentStore::local(folder.path()).expect("open the local store");
        let files = AttachmentService::new(store.clone(), schema(), UploadLimits::default());
        Self { db, app_pool, folder, store, files }
    }

    async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }

    /// Uploads `content` as `file_name` to company `company` for `user` through `files`, on a
    /// transaction of its own that commits on success and rolls back on failure.
    async fn upload_with(
        &self,
        files: &AttachmentService<ObjectContentStore>,
        user: Principal,
        (company, file_name, content): (i64, &str, &'static [u8]),
    ) -> Result<Attachment, FileError> {
        let mut conn = self.db.connect_as_app().await;
        let mut tx = conn.begin().await.expect("begin");
        let upload = Upload {
            principal: user,
            record: RecordRef { record_type: "company", id: company },
            file_name,
            content: Bytes::from_static(content),
            is_private: true,
        };
        let result = files.upload(&mut tx, upload).await;
        if result.is_ok() {
            tx.commit().await.expect("commit");
        } else {
            tx.rollback().await.expect("roll back");
        }
        result
    }

    /// [`Fixture::upload_with`] the default service.
    async fn upload(
        &self,
        user: Principal,
        file: (i64, &str, &'static [u8]),
    ) -> Result<Attachment, FileError> {
        self.upload_with(&self.files, user, file).await
    }

    /// Rows in `attachment`, of every tenant.
    async fn attachment_rows(&self) -> i64 {
        self.db.count("attachment").await
    }

    /// Files anywhere under the store's folder.
    fn stored_files(&self) -> usize {
        files_under(self.folder.path())
    }
}

fn files_under(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .expect("read the folder")
        .map(|entry| {
            let entry = entry.expect("read an entry");
            if entry.file_type().expect("file type").is_dir() {
                files_under(&entry.path())
            } else {
                1
            }
        })
        .sum()
}

/// Creates a user of `tenant` with `email` and gives them `roles` (by name), as the application
/// role, returning who they are.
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

/// Restricts `user` to company `company` of their tenant, wherever companies appear.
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

/// A user of `TENANT` who may read and write companies (Accounts Manager).
async fn manager(f: &Fixture) -> Principal {
    let mut conn = f.db.connect_as_app().await;
    add_user(&mut conn, TENANT, ("manager@example.com", &["Accounts Manager"])).await
}

fn refusal(result: Result<impl std::fmt::Debug, FileError>) -> Option<Refusal> {
    match result {
        Err(FileError::Refused(refusal)) => Some(refusal),
        _ => None,
    }
}

#[tokio::test]
async fn an_upload_downloads_as_the_same_bytes_and_digest() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let stored = f.upload(user, (COMPANY, "Drawing 1.pdf", PDF)).await.expect("upload");
    assert_eq!(stored.file_name, "Drawing 1.pdf");
    assert_eq!(stored.content_type, "application/pdf");
    assert_eq!(stored.size, u64::try_from(PDF.len()).unwrap());
    assert_eq!(stored.digest, Sha256Digest::of(PDF));
    assert!(stored.is_private);

    let mut conn = f.db.connect_as_app().await;
    let download = f.files.download(&mut conn, (user, stored.id)).await.expect("download");
    assert_eq!(download.content.as_ref(), PDF);
    assert_eq!(Sha256Digest::of(&download.content), stored.digest);
    assert_eq!(download.attachment, stored);
    let record = RecordRef { record_type: "company", id: COMPANY };
    let listed = f.files.list(&mut conn, (user, record)).await.expect("list");
    assert_eq!(listed, std::slice::from_ref(&stored));

    // The content is under the tenant and digest, and the row says so.
    let key = stored.content_key();
    let file = f.folder.path().join(key.path());
    assert_eq!(std::fs::read(file).expect("the stored file"), PDF);
    let storage_key: String = sqlx::query_scalar(
        "SELECT storage_key::text FROM attachment WHERE tenant_id = $1 AND id = $2",
    )
    .bind(TENANT)
    .bind(stored.id)
    .fetch_one(&mut conn)
    .await
    .expect("read the row");
    assert_eq!(storage_key, key.path());
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn the_same_content_twice_in_a_tenant_is_stored_once() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let first = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("first upload");
    let second = f.upload(user, (OTHER_COMPANY, "b.pdf", PDF)).await.expect("second upload");
    assert_ne!(first.id, second.id);
    assert_eq!(first.content_key(), second.content_key());
    assert_eq!(f.attachment_rows().await, 2);
    assert_eq!(f.stored_files(), 1);
    f.finish().await;
}

#[tokio::test]
async fn a_user_who_cannot_read_the_record_is_refused_and_kept_apart_from_not_found() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let other = f.upload(user, (OTHER_COMPANY, "other.pdf", PDF)).await.expect("upload");
    let mut conn = f.db.connect_as_app().await;
    let held = add_user(&mut conn, TENANT, ("held@example.com", &["Accounts User"])).await;
    restrict_to_company(&mut conn, held, COMPANY).await;
    let nobody = add_user(&mut conn, TENANT, ("nobody@example.com", &[])).await;

    let download = f.files.download(&mut conn, (held, other.id)).await;
    assert_eq!(refusal(download), Some(Refusal::RestrictedRecord));
    let download = f.files.download(&mut conn, (nobody, other.id)).await;
    assert_eq!(refusal(download), Some(Refusal::NoRule));
    let record = RecordRef { record_type: "company", id: OTHER_COMPANY };
    let list = f.files.list(&mut conn, (held, record)).await;
    assert_eq!(refusal(list), Some(Refusal::RestrictedRecord));
    let missing = f.files.download(&mut conn, (user, other.id.saturating_add(1000))).await;
    assert!(matches!(missing, Err(FileError::NotFound)), "{missing:?}");
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn a_user_who_may_only_read_cannot_upload_or_delete() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let stored = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("upload");
    let mut conn = f.db.connect_as_app().await;
    let reader = add_user(&mut conn, TENANT, ("reader@example.com", &["Accounts User"])).await;
    assert!(f.files.download(&mut conn, (reader, stored.id)).await.is_ok());
    let upload = f.upload(reader, (COMPANY, "b.pdf", OTHER_PDF)).await;
    assert_eq!(refusal(upload), Some(Refusal::NoRule));
    let delete = f.files.delete(&mut conn, (reader, stored.id)).await;
    assert_eq!(refusal(delete), Some(Refusal::NoRule));
    assert_eq!(f.attachment_rows().await, 1);
    assert_eq!(f.stored_files(), 1);
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn an_upload_to_a_record_that_does_not_exist_is_not_found() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let missing = f.upload(user, (999, "a.pdf", PDF)).await;
    assert!(matches!(missing, Err(FileError::NotFound)), "{missing:?}");
    assert_eq!(f.attachment_rows().await, 0);
    assert_eq!(f.stored_files(), 0);
    f.finish().await;
}

#[tokio::test]
async fn oversized_and_disallowed_files_leave_no_row_and_no_content() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let small = UploadLimits { max_size: 16, allowed: FileKind::ALL.to_vec() };
    let strict = AttachmentService::new(f.store.clone(), schema(), small);
    let too_large = f.upload_with(&strict, user, (COMPANY, "big.pdf", PDF)).await;
    assert!(
        matches!(too_large, Err(FileError::Rejected(CheckError::TooLarge { max: 16 }))),
        "{too_large:?}"
    );
    let cases: [(&str, &'static [u8], CheckError); 3] = [
        ("tool.exe", b"MZ\x90\0\x03", CheckError::TypeNotAllowed { extension: "exe".to_owned() }),
        ("fake.pdf", b"MZ\x90\0\x03", CheckError::ContentMismatch { extension: "pdf".to_owned() }),
        ("../escape.pdf", PDF, CheckError::Name(erpcraft_files::checks::NameError::PathSeparator)),
    ];
    for (name, content, expected) in cases {
        let refused = f.upload(user, (COMPANY, name, content)).await;
        match refused {
            Err(FileError::Rejected(error)) => assert_eq!(error, expected, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
    assert_eq!(f.attachment_rows().await, 0);
    assert_eq!(f.stored_files(), 0);
    let key = ContentKey::new(TenantId(TENANT), Sha256Digest::of(PDF));
    assert!(!f.store.exists(&key).await.expect("ask the store"));
    f.finish().await;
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

#[tokio::test]
async fn another_tenants_attachment_is_never_returned() {
    let f = Fixture::new().await;
    add_other_tenant(&f.db).await;
    let user = manager(&f).await;
    let stored = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("upload");
    // The other tenant's users act on a connection acting for their own tenant, as the server
    // runs their requests.
    let mut conn = f.db.connect_as_app_for(OTHER_TENANT).await;
    let outsider =
        add_user(&mut conn, OTHER_TENANT, ("admin@example.com", &["System Manager"])).await;
    let download = f.files.download(&mut conn, (outsider, stored.id)).await;
    assert!(matches!(download, Err(FileError::NotFound)), "{download:?}");
    let delete = f.files.delete(&mut conn, (outsider, stored.id)).await;
    assert!(matches!(delete, Err(FileError::NotFound)), "{delete:?}");
    // The same user id asked about in the other tenant is someone else there, or nobody.
    let elsewhere = Principal { tenant_id: TenantId(OTHER_TENANT), ..user };
    let download = f.files.download(&mut conn, (elsewhere, stored.id)).await;
    assert!(matches!(download, Err(FileError::NotFound)), "{download:?}");
    assert_eq!(f.attachment_rows().await, 1);
    drop(conn);
    f.finish().await;
}

/// The digests queued for the sweep, sorted, as the superuser of `db` reads them (the queue is
/// per tenant; the sweep reads it across tenants through `attachment_sweep_next`).
async fn queued(db: &TestDb) -> Vec<String> {
    sqlx::query_scalar("SELECT sha256::text FROM attachment_sweep_queue ORDER BY 1")
        .fetch_all(&db.pool)
        .await
        .expect("read the queue")
}

#[tokio::test]
async fn deleting_a_record_deletes_its_attachments_and_the_sweep_keeps_shared_content() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let kept = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("upload to the first");
    f.upload(user, (OTHER_COMPANY, "a copy.pdf", PDF)).await.expect("the same to the second");
    let only = f.upload(user, (OTHER_COMPANY, "b.pdf", OTHER_PDF)).await.expect("upload");
    assert_eq!(f.stored_files(), 2);

    let mut conn = f.db.connect_as_app().await;
    sqlx::query("DELETE FROM company WHERE tenant_id = $1 AND id = $2")
        .bind(TENANT)
        .bind(OTHER_COMPANY)
        .execute(&mut conn)
        .await
        .expect("delete the second company");
    assert_eq!(f.attachment_rows().await, 1);
    let mut digests = vec![kept.digest.to_string(), only.digest.to_string()];
    digests.sort();
    assert_eq!(queued(&f.db).await, digests);

    let report = f.files.sweep(&f.app_pool, 100).await.expect("sweep");
    assert_eq!((report.removed, report.kept, report.busy), (1, 1, 0));
    assert!(f.store.exists(&kept.content_key()).await.expect("ask the store"));
    assert!(!f.store.exists(&only.content_key()).await.expect("ask the store"));
    assert!(queued(&f.db).await.is_empty());
    let download = f.files.download(&mut conn, (user, kept.id)).await.expect("still there");
    assert_eq!(download.content.as_ref(), PDF);
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn deleting_an_attachment_removes_its_content_at_the_next_sweep() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let stored = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("upload");
    let mut conn = f.db.connect_as_app().await;
    let deleted = f.files.delete(&mut conn, (user, stored.id)).await.expect("delete");
    assert_eq!(deleted, stored);
    assert_eq!(f.attachment_rows().await, 0);
    // Rows go at once; content waits for the sweep, after the commit.
    assert_eq!(f.stored_files(), 1);
    let report = f.files.sweep(&f.app_pool, 100).await.expect("sweep");
    assert_eq!(report.removed, 1);
    assert_eq!(f.stored_files(), 0);
    let again = f.files.sweep(&f.app_pool, 100).await.expect("sweep again");
    assert_eq!((again.removed, again.kept, again.busy), (0, 0, 0));
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn the_sweep_leaves_content_whose_lock_an_upload_holds() {
    let f = Fixture::new().await;
    let user = manager(&f).await;
    let stored = f.upload(user, (COMPANY, "a.pdf", PDF)).await.expect("upload");
    let mut conn = f.db.connect_as_app().await;
    f.files.delete(&mut conn, (user, stored.id)).await.expect("delete");
    // An upload of the same content, not yet committed, holds the content's lock.
    let mut uploading = f.db.connect_as_app().await;
    let mut tx = uploading.begin().await.expect("begin");
    let upload = Upload {
        principal: user,
        record: RecordRef { record_type: "company", id: COMPANY },
        file_name: "again.pdf",
        content: Bytes::from_static(PDF),
        is_private: true,
    };
    f.files.upload(&mut tx, upload).await.expect("upload again");
    let report = f.files.sweep(&f.app_pool, 100).await.expect("sweep while it is held");
    assert_eq!((report.removed, report.busy), (0, 1));
    tx.commit().await.expect("commit the upload");
    let report = f.files.sweep(&f.app_pool, 100).await.expect("sweep after the commit");
    assert_eq!((report.removed, report.kept), (0, 1));
    assert!(f.store.exists(&stored.content_key()).await.expect("ask the store"));
    drop(conn);
    f.finish().await;
}

/// A valid attachment row of `TENANT` on `COMPANY` for `PDF`, as an INSERT whose values the
/// test may replace: `(column, SQL expression)` pairs from the test itself.
async fn insert_row(conn: &mut PgConnection, changes: &[(&str, &str)]) -> Result<(), sqlx::Error> {
    let digest = Sha256Digest::of(PDF);
    let key = ContentKey::new(TenantId(TENANT), digest.clone()).path();
    let mut values = vec![
        ("tenant_id", TENANT.to_string()),
        ("name", "md5(random()::text)".to_owned()),
        ("attached_to_record_type", "'company'".to_owned()),
        ("attached_to_id", COMPANY.to_string()),
        ("file_name", "'a.pdf'".to_owned()),
        ("file_size", "10".to_owned()),
        ("content_type", "'application/pdf'".to_owned()),
        ("sha256", format!("'{digest}'")),
        ("storage_key", format!("'{key}'")),
    ];
    for (column, value) in changes {
        let slot = values.iter_mut().find(|(name, _)| name == column).expect("a known column");
        slot.1 = (*value).to_owned();
    }
    let columns: Vec<&str> = values.iter().map(|(name, _)| *name).collect();
    let exprs: Vec<&str> = values.iter().map(|(_, value)| value.as_str()).collect();
    let sql =
        format!("INSERT INTO attachment ({}) VALUES ({})", columns.join(", "), exprs.join(", "));
    sqlx::query(AssertSqlSafe(sql)).execute(conn).await.map(|_| ())
}

#[tokio::test]
async fn the_database_refuses_rows_that_break_the_rules() {
    let f = Fixture::new().await;
    let mut conn = f.db.connect_as_app().await;
    insert_row(&mut conn, &[]).await.expect("a valid row");
    let other_key = ContentKey::new(TenantId(OTHER_TENANT), Sha256Digest::of(PDF)).path();
    let other_key = format!("'{other_key}'");
    let upper = format!("'{}'", Sha256Digest::of(PDF).as_str().to_uppercase());
    // The trigger runs before the checks, so a record type that takes no attachments (not a
    // table, a table without the delete trigger, a child table, `attachment` itself) is refused
    // as a missing record; the shape check stays as a second line.
    for (changes, code) in [
        (vec![("attached_to_id", "999")], FOREIGN_KEY_VIOLATION),
        (vec![("attached_to_record_type", "'tenants'")], FOREIGN_KEY_VIOLATION),
        (vec![("attached_to_record_type", "'ledger_journals'")], FOREIGN_KEY_VIOLATION),
        (vec![("attached_to_record_type", "'user__roles'")], FOREIGN_KEY_VIOLATION),
        (vec![("attached_to_record_type", "'attachment'")], FOREIGN_KEY_VIOLATION),
        (vec![("attached_to_record_type", "'Company; --'")], FOREIGN_KEY_VIOLATION),
        (vec![("file_size", "-1")], CHECK_VIOLATION),
        (vec![("sha256", upper.as_str())], CHECK_VIOLATION),
        (vec![("storage_key", other_key.as_str())], CHECK_VIOLATION),
        (vec![("file_name", "'../a.pdf'")], CHECK_VIOLATION),
        (vec![("file_name", "'.hidden.pdf'")], CHECK_VIOLATION),
        (vec![("file_name", "'a.pdf.'")], CHECK_VIOLATION),
        (vec![("file_name", "'a' || chr(10) || '.pdf'")], CHECK_VIOLATION),
        (vec![("content_type", "'not a type'")], CHECK_VIOLATION),
    ] {
        let error = insert_row(&mut conn, &changes).await.expect_err("refused");
        assert_eq!(sqlstate(&error).as_deref(), Some(code), "{changes:?}");
    }
    drop(conn);
    f.finish().await;
}

#[tokio::test]
async fn every_record_table_deletes_its_attachments_with_its_records() {
    let f = Fixture::new().await;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_trigger AS t JOIN pg_class AS c ON c.oid = t.tgrelid \
          WHERE t.tgname = $1 AND NOT t.tgisinternal \
            AND c.relnamespace = (SELECT oid FROM pg_namespace WHERE nspname = current_schema())",
    )
    .bind(ATTACHMENT_DELETE_TRIGGER)
    .fetch_all(&f.db.pool)
    .await
    .expect("read the triggers");
    let schema = schema();
    for record_type in schema.record_types() {
        assert_eq!(
            tables.contains(&record_type.name),
            record_type.takes_attachments(),
            "{}: a table that takes attachments must carry {ATTACHMENT_DELETE_TRIGGER}, and no \
             other (20261215100000_attachments.sql; erpcraft-meta generates it since #27)",
            record_type.name
        );
    }
    f.finish().await;
}

#[tokio::test]
async fn the_application_role_reads_inserts_and_deletes_attachments_but_never_updates_them() {
    let f = Fixture::new().await;
    let mut conn = f.db.connect_as_app().await;
    insert_row(&mut conn, &[]).await.expect("insert");
    for statement in [
        "SELECT count(*) FROM attachment WHERE tenant_id = $1",
        "SELECT count(*) FROM attachment_sweep_queue WHERE tenant_id = $1",
        "DELETE FROM attachment WHERE tenant_id = $1",
        "DELETE FROM attachment_sweep_queue WHERE tenant_id = $1",
    ] {
        sqlx::query(statement).bind(TENANT).execute(&mut conn).await.expect(statement);
    }
    insert_row(&mut conn, &[]).await.expect("insert again");
    for statement in [
        "UPDATE attachment SET is_private = false WHERE tenant_id = $1",
        "UPDATE attachment SET file_name = 'b.pdf' WHERE tenant_id = $1",
        "INSERT INTO attachment_sweep_queue (tenant_id, sha256) VALUES ($1, repeat('a', 64))",
        "UPDATE attachment_sweep_queue SET queued_at = now() WHERE tenant_id = $1",
        // Only `attachment_sweep_mark_tried` writes a try (20270102090000).
        "UPDATE attachment_sweep_queue SET tried_at = now() WHERE tenant_id = $1",
    ] {
        let error = sqlx::query(statement).bind(TENANT).execute(&mut conn).await;
        let error = match error {
            Err(error) => error,
            Ok(_) => panic!("allowed: {statement}"),
        };
        assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    let truncate = sqlx::raw_sql("TRUNCATE attachment").execute(&mut conn).await;
    let error = truncate.expect_err("the application role may not truncate");
    assert_eq!(sqlstate(&error).as_deref(), Some(INSUFFICIENT_PRIVILEGE));
    drop(conn);
    f.finish().await;
}
