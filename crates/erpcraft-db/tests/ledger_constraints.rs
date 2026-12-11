// SPDX-License-Identifier: AGPL-3.0-only
//! Postgres refuses bad books even when the application is bypassed (`docs/plan.md`, "5. The
//! database as the last line"). Every statement here is raw SQL sent straight to the server: no
//! kernel, no posting code, nothing a buggy or hostile caller could not also send. The roles and
//! privileges that keep the application inside these rules are tested in `ledger_roles.rs`.
//!
//! Needs `ERPCRAFT_TEST_DATABASE_URL` (see `common/mod.rs`). Built only with
//! `--features postgres-tests`.
//!
//! Expected values are hand-worked: each journal's per-currency sums are written in the comments.
// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use sqlx::{Connection, PgConnection, Row};

use common::{
    CHECK_VIOLATION, COMPANY, EUR, FOREIGN_KEY_VIOLATION, NOT_NULL_VIOLATION, OTHER_COMPANY,
    RESTRICT_VIOLATION, TENANT, TestDb, USD, insert_journal, post, sqlstate,
};

#[tokio::test]
async fn balanced_multi_currency_journal_commits() {
    let db = TestDb::new().await;
    // USD: 1000 - 1000 = 0. EUR: 250 - 100 - 150 = 0.
    let lines =
        [(1, USD, "1000"), (2, USD, "-1000"), (3, EUR, "250"), (4, EUR, "-100"), (5, EUR, "-150")];
    post(&db.pool, &lines).await.expect("a balanced journal commits");
    assert_eq!(db.count("ledger_postings").await, 5);
    db.drop_db().await;
}

#[tokio::test]
async fn account_ids_at_both_ends_of_bigint_are_stored_and_read_back() {
    let db = TestDb::new().await;
    let journal = post(&db.pool, &[(i64::MIN, USD, "700"), (i64::MAX, USD, "-700")])
        .await
        .expect("extreme account ids commit");
    let accounts: Vec<i64> = sqlx::query_scalar(
        "SELECT account_id FROM ledger_postings WHERE journal_id = $1 ORDER BY account_id",
    )
    .bind(journal)
    .fetch_all(&db.pool)
    .await
    .expect("read the accounts back");
    assert_eq!(accounts, vec![i64::MIN, i64::MAX]);
    db.drop_db().await;
}

#[tokio::test]
async fn unbalanced_journal_is_refused_at_commit() {
    let db = TestDb::new().await;
    // USD: 1000 - 999 = 1.
    let err = post(&db.pool, &[(1, USD, "1000"), (2, USD, "-999")])
        .await
        .expect_err("an unbalanced journal must not commit");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    let constraint = err.as_database_error().and_then(|db| db.constraint());
    assert_eq!(constraint, Some("ledger_postings_balanced"), "{err}");
    assert_eq!(db.count("ledger_journals").await, 0);
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn unbalanced_journal_sent_as_one_raw_script_is_refused() {
    let db = TestDb::new().await;
    // The simple query protocol, as psql sends it. USD: 500 + 0 = 500.
    let script = "BEGIN;
        INSERT INTO ledger_journals (tenant_id, company_id) VALUES (1, 1);
        INSERT INTO ledger_postings
            (tenant_id, company_id, journal_id, account_id, currency, amount)
            SELECT 1, 1, max(id), 1, 840, 500 FROM ledger_journals;
        COMMIT;";
    let mut conn = db.pool.acquire().await.expect("connection");
    let err = sqlx::raw_sql(script)
        .execute(&mut *conn)
        .await
        .expect_err("COMMIT refuses the unbalanced journal");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    drop(conn);
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn journal_balanced_in_total_but_not_per_currency_is_refused() {
    let db = TestDb::new().await;
    // Total: 500 - 500 = 0, but USD: 500 and EUR: -500.
    let err = post(&db.pool, &[(1, USD, "500"), (2, EUR, "-500")])
        .await
        .expect_err("each currency must balance on its own");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn line_that_unbalances_a_committed_journal_is_refused() {
    let db = TestDb::new().await;
    // First transaction: USD 700 - 700 = 0. Second adds USD 1 to the same journal: 1.
    let journal = post(&db.pool, &[(1, USD, "700"), (2, USD, "-700")])
        .await
        .expect("a balanced journal commits");
    let mut tx = db.pool.begin().await.expect("begin");
    sqlx::query(
        "INSERT INTO ledger_postings \
         (tenant_id, company_id, journal_id, account_id, currency, amount) \
         VALUES ($1, $2, $3, 1, $4, 1)",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(journal)
    .bind(USD)
    .execute(&mut *tx)
    .await
    .expect("accepted until COMMIT");
    let err = tx.commit().await.expect_err("the journal no longer balances");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    assert_eq!(db.count("ledger_postings").await, 2);
    db.drop_db().await;
}

#[tokio::test]
async fn amounts_cover_exactly_the_kernels_i128_range() {
    let db = TestDb::new().await;
    // USD: i128::MIN + i128::MAX + 1 = -2^127 + (2^127 - 1) + 1 = 0.
    let (min, max) = (i128::MIN.to_string(), i128::MAX.to_string());
    post(&db.pool, &[(1, USD, &min), (2, USD, &max), (3, USD, "1")])
        .await
        .expect("amounts at both i128 limits are stored");

    // 2^127 is one past i128::MAX: the amount CHECK refuses the line as soon as it is inserted.
    let past_max = i128::MIN.unsigned_abs().to_string();
    let mut tx = db.pool.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("journal");
    let err = sqlx::query(
        "INSERT INTO ledger_postings \
         (tenant_id, company_id, journal_id, account_id, currency, amount) \
         VALUES ($1, $2, $3, 1, $4, $5::numeric)",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(journal)
    .bind(USD)
    .bind(&past_max)
    .execute(&mut *tx)
    .await
    .expect_err("2^127 does not fit in i128");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    drop(tx);
    assert_eq!(db.count("ledger_postings").await, 3);
    db.drop_db().await;
}

#[tokio::test]
async fn changes_to_ledger_rows_are_refused() {
    let db = TestDb::new().await;
    post(&db.pool, &[(1, USD, "1000"), (2, USD, "-1000")])
        .await
        .expect("a balanced journal commits");
    let statements = [
        "UPDATE ledger_postings SET amount = 0",
        "UPDATE ledger_postings SET amount = amount WHERE false",
        "DELETE FROM ledger_postings",
        "DELETE FROM ledger_postings WHERE false",
        "TRUNCATE ledger_postings",
        "UPDATE ledger_journals SET recorded_at = now()",
        "DELETE FROM ledger_journals",
        "TRUNCATE ledger_journals CASCADE",
    ];
    for statement in statements {
        let err = sqlx::query(statement).execute(&db.pool).await.expect_err(statement);
        assert_eq!(sqlstate(&err).as_deref(), Some(RESTRICT_VIOLATION), "{statement}: {err}");
    }
    let sums: Vec<(i16, String)> =
        sqlx::query_as("SELECT currency, sum(amount)::text FROM ledger_postings GROUP BY currency")
            .fetch_all(&db.pool)
            .await
            .expect("read back");
    assert_eq!(sums, vec![(USD, "0".to_owned())]);
    assert_eq!(db.count("ledger_postings").await, 2);
    assert_eq!(db.count("ledger_journals").await, 1);
    db.drop_db().await;
}

#[tokio::test]
async fn posting_into_another_companys_journal_is_refused() {
    let db = TestDb::new().await;
    // The journal belongs to COMPANY; the line claims OTHER_COMPANY. The composite foreign key
    // refuses it as soon as it is inserted, before the balance check runs.
    let mut tx = db.pool.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("journal");
    let err = sqlx::query(
        "INSERT INTO ledger_postings \
         (tenant_id, company_id, journal_id, account_id, currency, amount) \
         VALUES ($1, $2, $3, 1, $4, 0)",
    )
    .bind(TENANT)
    .bind(OTHER_COMPANY)
    .bind(journal)
    .bind(USD)
    .execute(&mut *tx)
    .await
    .expect_err("a line cannot cross into another company's journal");
    assert_eq!(sqlstate(&err).as_deref(), Some(FOREIGN_KEY_VIOLATION), "{err}");
    drop(tx);
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn journal_without_a_company_is_refused() {
    let db = TestDb::new().await;
    let err = sqlx::query("INSERT INTO ledger_journals (tenant_id) VALUES ($1)")
        .bind(TENANT)
        .execute(&db.pool)
        .await
        .expect_err("company_id is required");
    assert_eq!(sqlstate(&err).as_deref(), Some(NOT_NULL_VIOLATION), "{err}");
    db.drop_db().await;
}

/// The message of a database error, or `""` if `err` is not one.
fn message(err: &sqlx::Error) -> String {
    err.as_database_error().map(|db| db.message().to_owned()).unwrap_or_default()
}

/// The balance check's message for `journal` when its USD postings sum to `total`.
fn unbalanced_message(journal: i64, total: i64) -> String {
    format!(
        "journal {journal} does not balance: its postings in currency {USD} sum to {total}, not 0"
    )
}

/// Inserts `count` USD lines into `journal` with one statement: lines 1 to `count - 1` are 1 each
/// and line `count` is `last`.
async fn insert_many(
    conn: &mut PgConnection,
    journal: i64,
    count: i64,
    last: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ledger_postings \
         (tenant_id, company_id, journal_id, account_id, currency, amount) \
         SELECT $1, $2, $3, n, $4, CASE WHEN n = $5 THEN $6::numeric ELSE 1 END \
           FROM generate_series(1, $5) AS n",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(journal)
    .bind(USD)
    .bind(count)
    .bind(last)
    .execute(conn)
    .await?;
    Ok(())
}

/// Inserts one USD line of `amount` into `journal`.
async fn insert_line(conn: &mut PgConnection, journal: i64, amount: &str) {
    sqlx::query(
        "INSERT INTO ledger_postings \
         (tenant_id, company_id, journal_id, account_id, currency, amount) \
         VALUES ($1, $2, $3, 1, $4, $5::numeric)",
    )
    .bind(TENANT)
    .bind(COMPANY)
    .bind(journal)
    .bind(USD)
    .bind(amount)
    .execute(conn)
    .await
    .expect("accepted until the check runs");
}

/// Scans of `ledger_postings` (sequential and index) counted so far by the statistics system.
/// Stats are flushed lazily, so this forces the session's pending counts out first.
async fn postings_scans(conn: &mut PgConnection) -> i64 {
    sqlx::raw_sql("SELECT pg_stat_force_next_flush()")
        .execute(&mut *conn)
        .await
        .expect("force the next stats flush");
    sqlx::raw_sql("SELECT pg_stat_clear_snapshot()")
        .execute(&mut *conn)
        .await
        .expect("drop any cached stats snapshot");
    sqlx::query(
        "SELECT seq_scan + coalesce(idx_scan, 0) FROM pg_stat_user_tables \
          WHERE relname = 'ledger_postings'",
    )
    .fetch_one(&mut *conn)
    .await
    .expect("read the scan counts")
    .get(0)
}

/// A journal of 2,000 lines is summed once at COMMIT, not once per line. The work is counted, not
/// timed: committing it may scan ledger_postings only a handful of times. Before #43 every line's
/// deferred check summed the whole journal, so the same commit scanned it about 2,000 times and
/// the bound below fails.
#[tokio::test]
async fn journal_of_many_postings_is_checked_once_at_commit() {
    const LINES: i64 = 2_000;
    // One sum is one index or sequential scan; the rest is headroom for planner choices.
    const MAX_SCANS: i64 = 10;
    let db = TestDb::new().await;
    // One connection of its own, so the stats it flushes are exactly this test's.
    let mut conn = PgConnection::connect_with(&db.admin.clone().database(&db.name))
        .await
        .expect("connect to the test database");

    // USD: 1999 lines of 1, then -1999: 1999 - 1999 = 0.
    let before = postings_scans(&mut conn).await;
    let mut tx = conn.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("journal");
    insert_many(&mut tx, journal, LINES, "-1999").await.expect("lines");
    tx.commit().await.expect("a balanced journal of 2,000 lines commits");
    let scans = postings_scans(&mut conn).await - before;
    assert!(scans < MAX_SCANS, "committing 2,000 lines scanned ledger_postings {scans} times");
    assert_eq!(db.count("ledger_postings").await, LINES);

    // USD: 1999 lines of 1, then -1998: 1999 - 1998 = 1.
    let mut tx = conn.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("journal");
    insert_many(&mut tx, journal, LINES, "-1998").await.expect("lines");
    let err = tx.commit().await.expect_err("one unit off in 2,000 lines is refused");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    assert_eq!(message(&err), unbalanced_message(journal, 1));
    assert_eq!(db.count("ledger_postings").await, LINES);
    conn.close().await.expect("close");
    db.drop_db().await;
}

#[tokio::test]
async fn insert_skipped_by_on_conflict_leaves_no_pending_mark() {
    let db = TestDb::new().await;
    // USD: 600 - 600 = 0.
    let journal = post(&db.pool, &[(1, USD, "600"), (2, USD, "-600")])
        .await
        .expect("a balanced journal commits");
    let taken: i64 = sqlx::query("SELECT min(id) FROM ledger_postings")
        .fetch_one(&db.pool)
        .await
        .expect("an existing posting id")
        .get(0);
    // Re-inserting an existing id is skipped by ON CONFLICT: no row, so no balance check and no
    // pending mark for one.
    let mut tx = db.pool.begin().await.expect("begin");
    let inserted = sqlx::query(
        "INSERT INTO ledger_postings \
         (id, tenant_id, company_id, journal_id, account_id, currency, amount) \
         OVERRIDING SYSTEM VALUE \
         VALUES ($1, $2, $3, $4, 1, $5, 1) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(taken)
    .bind(TENANT)
    .bind(COMPANY)
    .bind(journal)
    .bind(USD)
    .execute(&mut *tx)
    .await
    .expect("a conflicting insert is skipped, not refused")
    .rows_affected();
    assert_eq!(inserted, 0);
    tx.commit().await.expect("nothing was inserted, so the commit succeeds");
    // Read as the test's superuser: the application role cannot see this table.
    assert_eq!(db.count("ledger_balance_pending").await, 0);
    assert_eq!(db.count("ledger_postings").await, 2);
    db.drop_db().await;
}

#[tokio::test]
async fn every_journal_of_a_transaction_is_checked() {
    let db = TestDb::new().await;
    // First journal USD: 300 - 300 = 0. Second: 5. Both in one transaction.
    let mut tx = db.pool.begin().await.expect("begin");
    let balanced = insert_journal(&mut tx).await.expect("journal");
    insert_line(&mut tx, balanced, "300").await;
    insert_line(&mut tx, balanced, "-300").await;
    let unbalanced = insert_journal(&mut tx).await.expect("journal");
    insert_line(&mut tx, unbalanced, "5").await;
    let err = tx.commit().await.expect_err("the second journal does not balance");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    assert_eq!(message(&err), unbalanced_message(unbalanced, 5));
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn journal_extended_after_an_immediate_check_is_checked_again() {
    let db = TestDb::new().await;
    // USD: 1000 - 1000 = 0 when checked early by SET CONSTRAINTS ... IMMEDIATE; then one more
    // line of 1 makes it 1, and COMMIT must check the journal again.
    let mut tx = db.pool.begin().await.expect("begin");
    let journal = insert_journal(&mut tx).await.expect("journal");
    insert_line(&mut tx, journal, "1000").await;
    insert_line(&mut tx, journal, "-1000").await;
    sqlx::raw_sql("SET CONSTRAINTS ledger_postings_balanced IMMEDIATE")
        .execute(&mut *tx)
        .await
        .expect("the balanced journal passes the early check");
    sqlx::raw_sql("SET CONSTRAINTS ledger_postings_balanced DEFERRED")
        .execute(&mut *tx)
        .await
        .expect("back to deferred");
    insert_line(&mut tx, journal, "1").await;
    let err = tx.commit().await.expect_err("the line added after the early check unbalances it");
    assert_eq!(sqlstate(&err).as_deref(), Some(CHECK_VIOLATION), "{err}");
    assert_eq!(db.count("ledger_postings").await, 0);
    db.drop_db().await;
}

#[tokio::test]
async fn temporary_tables_cannot_stand_in_for_the_ledger() {
    let db = TestDb::new().await;
    // A session's temporary tables are searched before the schema unless search_path names
    // pg_temp. Temporary look-alikes must not change what the balance check reads or records.
    // USD: 500, inserted into the real table by its schema-qualified name.
    let mut conn = PgConnection::connect_with(&db.admin.clone().database(&db.name))
        .await
        .expect("a connection of its own, so its temporary tables die with it");
    let look_alikes = "CREATE TEMP TABLE ledger_postings
            (journal_id bigint, currency smallint, amount numeric);
        CREATE TEMP TABLE ledger_balance_pending (xact_id xid8, journal_id bigint);";
    sqlx::raw_sql(look_alikes).execute(&mut conn).await.expect("create the look-alikes");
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
