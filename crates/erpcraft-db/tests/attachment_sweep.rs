// SPDX-License-Identifier: AGPL-3.0-only
//! erpcraft-files' sweep against the migrated database, where it meets deletes that have not
//! ended: the last row with a content, deleted by a transaction still open, keeps the queue
//! entry (and the content) until that transaction commits, after which the next sweep removes
//! the content; a delete that rolled back leaves a row the sweep keeps the content for; and a
//! stop asked between contents ends the sweep there. Every interleaving is driven from the test
//! by holding a second connection's transaction open; nothing waits on a timer. Built only with
//! `--features postgres-tests`.
//!
//! Not shown here: a delete that begins after the sweep has deleted the queue entry and counted
//! the rows. Its trigger's insert waits for the sweep's transaction (it conflicts with the entry
//! being deleted) and then queues a fresh entry; the sweep's two statements run inside one call,
//! so the test can't stop between them without a hook in the code.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use erpcraft_auth::{Principal, TenantId, UserId};
use erpcraft_files::checks::UploadLimits;
use erpcraft_files::{
    Attachment, AttachmentService, ContentStore, ObjectContentStore, RecordRef, SweepReport, Upload,
};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Executor};

use common::{APP_ROLE, COMPANY, TENANT, TestDb};

/// A small PDF: what `infer` recognises as one.
const PDF: &[u8] = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\ntrailer\n%%EOF\n";

/// Another, different PDF.
const OTHER_PDF: &[u8] = b"%PDF-1.4\n% a second drawing\n%%EOF\n";

/// How many contents a test's sweep may take.
const LIMIT: i64 = 100;

/// A migrated database, a pool acting as the application role, an in-memory content store, the
/// service over them, and a user who may write companies.
struct Fixture {
    db: TestDb,
    app_pool: PgPool,
    store: ObjectContentStore,
    files: AttachmentService<ObjectContentStore>,
    user: Principal,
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
        let store = ObjectContentStore::in_memory();
        let schema = erpcraft_core::platform_schema().expect("the platform schema is accepted");
        let files = AttachmentService::new(store.clone(), schema, UploadLimits::default());
        let user = add_manager(&db).await;
        Self { db, app_pool, store, files, user }
    }

    async fn finish(self) {
        self.app_pool.close().await;
        self.db.drop_db().await;
    }

    /// Uploads `content` as `file_name` to the seeded company, committed.
    async fn upload(&self, file_name: &str, content: &'static [u8]) -> Attachment {
        let mut conn = self.db.connect_as_app().await;
        let mut tx = conn.begin().await.expect("begin");
        let upload = Upload {
            principal: self.user,
            record: RecordRef { record_type: "company", id: COMPANY },
            file_name,
            content: Bytes::from_static(content),
            is_private: true,
        };
        let stored = self.files.upload(&mut tx, upload).await.expect("upload");
        tx.commit().await.expect("commit");
        stored
    }

    /// Deletes `attachment`, committed.
    async fn delete(&self, attachment: &Attachment) {
        let mut conn = self.db.connect_as_app().await;
        self.files.delete(&mut conn, (self.user, attachment.id)).await.expect("delete");
    }

    async fn sweep(&self) -> SweepReport {
        self.files.sweep(&self.app_pool, LIMIT).await.expect("sweep")
    }

    /// Queued contents, of every tenant.
    async fn queued(&self) -> i64 {
        self.db.count("attachment_sweep_queue").await
    }

    async fn stored(&self, attachment: &Attachment) -> bool {
        self.store.exists(&attachment.content_key()).await.expect("ask the store")
    }
}

/// A user of the seeded tenant with Accounts Manager (write on companies).
async fn add_manager(db: &TestDb) -> Principal {
    let mut conn = db.connect_as_app().await;
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
         VALUES ($1, 'manager@example.com', 'manager@example.com', 'Test User', 'Staff') \
         RETURNING id",
    )
    .bind(TENANT)
    .fetch_one(&mut conn)
    .await
    .expect("create the user");
    sqlx::query(
        "INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
         SELECT $1, $2, 1, id FROM \"role\" \
          WHERE tenant_id = $1 AND role_name = 'Accounts Manager'",
    )
    .bind(TENANT)
    .bind(user)
    .execute(&mut conn)
    .await
    .expect("give the role");
    Principal { tenant_id: TenantId(TENANT), user_id: UserId(user) }
}

/// Two attachments of one content; the first deleted and committed, so the content is queued
/// while the second still names it.
async fn shared_with_one_deleted(f: &Fixture) -> Attachment {
    let first = f.upload("a.pdf", PDF).await;
    let second = f.upload("b.pdf", PDF).await;
    f.delete(&first).await;
    assert_eq!(f.queued().await, 1);
    second
}

#[tokio::test]
async fn a_last_row_deleted_by_an_open_transaction_keeps_the_entry_until_it_commits() {
    let f = Fixture::new().await;
    let last = shared_with_one_deleted(&f).await;
    // The last row goes in a transaction left open: its trigger finds the entry already queued
    // and queues nothing.
    let mut deleting = f.db.connect_as_app().await;
    let mut tx = deleting.begin().await.expect("begin");
    f.files.delete(&mut tx, (f.user, last.id)).await.expect("delete the last row");

    let report = f.sweep().await;

    assert_eq!((report.removed, report.kept, report.busy), (0, 0, 1));
    assert_eq!(f.queued().await, 1, "the entry stays for the next sweep");
    assert!(f.stored(&last).await);
    tx.commit().await.expect("commit the delete");
    let report = f.sweep().await;
    assert_eq!((report.removed, report.kept, report.busy), (1, 0, 0));
    assert_eq!(f.queued().await, 0);
    assert!(!f.stored(&last).await, "no row has the content any more");
    drop(deleting);
    f.finish().await;
}

#[tokio::test]
async fn a_delete_that_rolled_back_leaves_a_row_the_content_is_kept_for() {
    let f = Fixture::new().await;
    let last = shared_with_one_deleted(&f).await;
    let mut deleting = f.db.connect_as_app().await;
    let mut tx = deleting.begin().await.expect("begin");
    f.files.delete(&mut tx, (f.user, last.id)).await.expect("delete the last row");
    tx.rollback().await.expect("roll the delete back");

    let report = f.sweep().await;

    assert_eq!((report.removed, report.kept, report.busy), (0, 1, 0));
    assert_eq!(f.queued().await, 0);
    assert!(f.stored(&last).await);
    drop(deleting);
    f.finish().await;
}

#[tokio::test]
async fn a_stop_asked_between_contents_ends_the_sweep_there() {
    let f = Fixture::new().await;
    let first = f.upload("a.pdf", PDF).await;
    let second = f.upload("b.pdf", OTHER_PDF).await;
    f.delete(&first).await;
    f.delete(&second).await;
    assert_eq!(f.queued().await, 2);
    // Asked before each content: no the first time, yes the second.
    let asked = AtomicUsize::new(0);
    let stop = || asked.fetch_add(1, Ordering::SeqCst) > 0;

    let report = f.files.sweep_until(&f.app_pool, LIMIT, &stop).await.expect("sweep");

    assert_eq!((report.removed, report.stopped), (1, true));
    assert_eq!(f.queued().await, 1);
    assert!(report.first_error.is_none());
    let rest = f.sweep().await;
    assert_eq!((rest.removed, rest.stopped), (1, false));
    assert_eq!(f.queued().await, 0);
    f.finish().await;
}
