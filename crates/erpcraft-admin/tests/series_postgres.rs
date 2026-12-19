// SPDX-License-Identifier: AGPL-3.0-only
//! `series list` and `series set` against Postgres (#25): a tenant's counters listed; a counter
//! set forward, with its audit row naming the operator, and the next number taken after it being
//! the one set; the same set again changing nothing and writing no row; a next number already
//! given out refused with nothing written; an unknown tenant, prefix or pattern, and another
//! tenant's counter, refused; a prefix two patterns share needing the pattern; and a set made
//! while a create holds the counter waiting for it and counting from where the create left it.
//!
//! Numbers are taken as the server takes them for a create: `numbering_series_next`, as the
//! application role, in a transaction acting for the tenant (erpcraft-records' `store/series.rs`).

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use common::{OS_USER, TestDb, as_operator, migrated_by_admin};
use erpcraft_admin::cli::SeriesSetRequest;
use erpcraft_admin::operator::Admin;
use erpcraft_admin::series::{NextNumber, SeriesCounter, list_series, set_series_next};
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::{AdminError, Exit};
use sqlx::postgres::PgPool;
use sqlx::{Connection as _, PgConnection, Postgres, Transaction};

const ACME: &str = "Acme Ltd";
const OTHER: &str = "Other Ltd";
const PATTERN: &str = "SINV-.YYYY.-.#####";
const PREFIX: &str = "SINV-2026-";
/// A second pattern whose prefix is [`PREFIX`] too.
const SHORT_PATTERN: &str = "SINV-.YYYY.-.####";
/// How often to look for a session waiting on a lock before giving up: a bound, not a delay.
const MAX_POLLS: u32 = 100_000;
/// Acts as the application role until the transaction ends.
const AS_APP: &str = "SET LOCAL ROLE erpcraft_app";

/// A counter's audit row: tenant, record type, record id, record name, operation, system actor,
/// account, and the changed field with its old and new values, then the pattern beside it.
type AuditRow = (
    i64,
    String,
    i64,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// A migrated database with two tenants made by the program.
struct Fixture {
    db: TestDb,
    admin: Admin,
    acme: i64,
    other: i64,
}

impl Fixture {
    async fn new() -> Self {
        let db = migrated_by_admin().await;
        let admin = as_operator(&db.pool);
        let acme = create_tenant(&admin, ACME).await.expect("create Acme").id;
        let other = create_tenant(&admin, OTHER).await.expect("create Other").id;
        Self { db, admin, acme, other }
    }

    /// A connection of its own to the test database, outside the pool.
    async fn connect(&self) -> PgConnection {
        PgConnection::connect_with(&self.db.admin.clone().database(&self.db.name))
            .await
            .expect("connect to the test database")
    }

    /// Takes `count` numbers of `tenant`'s counter `(series, prefix)`, each in a create's
    /// transaction of its own that commits; the last one taken.
    async fn take(&self, tenant: i64, (series, prefix): (&str, &str), count: u32) -> i64 {
        let mut conn = self.connect().await;
        let mut last = 0;
        for _ in 0..count {
            let mut tx = begin_create(&mut conn, tenant).await;
            last = next_number(&mut tx, (tenant, series, prefix)).await.expect("a number");
            tx.commit().await.expect("commit");
        }
        conn.close().await.expect("close");
        last
    }

    /// Drops the database; the operator's handle on the pool goes first.
    async fn finish(self) {
        drop(self.admin);
        self.db.drop_db().await;
    }
}

/// A transaction on `conn` as a create's: the application role, acting for `tenant`.
async fn begin_create(conn: &mut PgConnection, tenant: i64) -> Transaction<'_, Postgres> {
    let mut tx = conn.begin().await.expect("begin");
    sqlx::raw_sql(AS_APP).execute(&mut *tx).await.expect("act as the application role");
    sqlx::query("SELECT set_config('erpcraft.tenant_id', $1::bigint::text, true)")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .expect("act for the tenant");
    tx
}

/// The next number of `tenant`'s counter `(series, prefix)`, as a create takes it.
async fn next_number(
    conn: &mut PgConnection,
    (tenant, series, prefix): (i64, &str, &str),
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT numbering_series_next($1, $2, $3)")
        .bind(tenant)
        .bind(series)
        .bind(prefix)
        .fetch_one(conn)
        .await
}

/// `series set` on `tenant`'s [`PREFIX`], of `series` if given, to give `next` next.
fn request(tenant: &str, series: Option<&str>, next: i64) -> SeriesSetRequest {
    SeriesSetRequest {
        tenant: tenant.to_owned(),
        prefix: PREFIX.to_owned(),
        series: series.map(str::to_owned),
        next: NextNumber::new(next).expect("a next number"),
    }
}

/// A counter as `series list` gives it.
fn counter(series: &str, current: i64) -> SeriesCounter {
    SeriesCounter { series: series.to_owned(), prefix: PREFIX.to_owned(), current }
}

/// The last number `tenant`'s counter `(series, PREFIX)` gave out, read as the owner.
async fn current(pool: &PgPool, (tenant, series): (i64, &str)) -> i64 {
    sqlx::query_scalar(
        "SELECT current FROM numbering_series WHERE tenant_id = $1 AND series = $2 AND prefix = $3",
    )
    .bind(tenant)
    .bind(series)
    .bind(PREFIX)
    .fetch_one(pool)
    .await
    .expect("read the counter")
}

/// The counters' audit rows, oldest first.
async fn audit_rows(pool: &PgPool) -> Vec<AuditRow> {
    sqlx::query_as(
        "SELECT tenant_id, record_type, record_id, record_name, operation, system_actor, os_user, \
                changes #>> '{fields,0,field}', changes #>> '{fields,0,old}', \
                changes #>> '{fields,0,new}', changes #>> '{fields,1,new}' \
           FROM audit_log WHERE record_type = 'numbering_series' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the audit rows")
}

/// The audit row of the operator moving `tenant`'s [`PATTERN`] counter from `from` to `to`.
fn set_row(tenant: i64, from: i64, to: i64) -> AuditRow {
    let text = |value: &str| Some(value.to_owned());
    (
        tenant,
        "numbering_series".to_owned(),
        tenant,
        text(PREFIX),
        "change".to_owned(),
        text("erpcraft_admin"),
        text(OS_USER),
        text("current"),
        text(&from.to_string()),
        text(&to.to_string()),
        text(PATTERN),
    )
}

/// Waits until a session of this database waits for a lock. Polls a bounded number of times, with
/// no clock.
async fn wait_for_a_lock_wait(pool: &PgPool) {
    for _ in 0..MAX_POLLS {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
              WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .expect("read pg_stat_activity");
        if waiting > 0 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the set never waited for the counter's row");
}

#[tokio::test]
async fn a_tenants_counters_are_listed_by_pattern_and_prefix() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    f.take(f.acme, (PATTERN, "SINV-2025-"), 1).await;
    f.take(f.acme, ("ACC-.#####", "ACC-"), 2).await;
    f.take(f.other, (PATTERN, PREFIX), 5).await;
    let listed = list_series(&f.admin, ACME).await;
    let unknown = list_series(&f.admin, "Nobody Ltd").await;
    f.finish().await;

    let at = |series: &str, prefix: &str, current: i64| SeriesCounter {
        series: series.to_owned(),
        prefix: prefix.to_owned(),
        current,
    };
    let expected =
        [at("ACC-.#####", "ACC-", 2), at(PATTERN, "SINV-2025-", 1), at(PATTERN, PREFIX, 3)];
    assert_eq!(listed.unwrap(), expected, "Acme's own counters only, by pattern then prefix");
    assert!(matches!(unknown, Err(AdminError::UnknownTenant(ref name)) if name == "Nobody Ltd"));
}

#[tokio::test]
async fn a_counter_set_forward_gives_the_number_set_next_with_its_audit_row() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    let set = set_series_next(&f.admin, &request(ACME, None, 1_000)).await.unwrap();
    let listed = list_series(&f.admin, ACME).await.unwrap();
    let after = f.take(f.acme, (PATTERN, PREFIX), 1).await;
    let rows = audit_rows(&f.db.pool).await;
    let acme = f.acme;
    f.finish().await;

    assert!(set.changed);
    assert_eq!((set.from, set.counter.clone()), (3, counter(PATTERN, 999)));
    assert_eq!(listed, [counter(PATTERN, 999)]);
    assert_eq!(after, 1_000, "the create after the set gets the number set");
    assert_eq!(rows, [set_row(acme, 3, 999)]);
}

#[tokio::test]
async fn the_same_set_again_changes_nothing_and_writes_no_row() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    let first = set_series_next(&f.admin, &request(ACME, None, 50)).await.unwrap();
    let again = set_series_next(&f.admin, &request(ACME, None, 50)).await.unwrap();
    let after = f.take(f.acme, (PATTERN, PREFIX), 1).await;
    let rows = audit_rows(&f.db.pool).await;
    let acme = f.acme;
    f.finish().await;

    assert!(first.changed);
    assert!(!again.changed, "the counter gives 50 next already");
    assert_eq!((again.from, again.counter), (49, counter(PATTERN, 49)));
    assert_eq!(after, 50);
    assert_eq!(rows, [set_row(acme, 3, 49)]);
}

#[tokio::test]
async fn a_next_number_already_given_out_is_refused_and_changes_nothing() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    let mut refusals = Vec::new();
    for asked in [1, 2, 3] {
        refusals.push(set_series_next(&f.admin, &request(ACME, None, asked)).await);
    }
    let held = current(&f.db.pool, (f.acme, PATTERN)).await;
    let after = f.take(f.acme, (PATTERN, PREFIX), 1).await;
    let rows = audit_rows(&f.db.pool).await;
    f.finish().await;

    for (refusal, asked) in refusals.into_iter().zip([1, 2, 3]) {
        let error = refusal.unwrap_err();
        assert_eq!(error.exit(), Exit::Failure);
        let AdminError::SeriesBelowUsed { prefix, last_given, asked: refused } = error else {
            panic!("{asked}: refused otherwise: {error:?}");
        };
        assert_eq!((prefix.as_str(), last_given, refused), (PREFIX, 3, asked));
    }
    assert_eq!(held, 3, "the counter stays where it was");
    assert_eq!(after, 4, "no number is given out twice");
    assert!(rows.is_empty());
}

#[tokio::test]
async fn an_unknown_tenant_prefix_or_pattern_and_another_tenants_counter_are_refused() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    f.take(f.other, (PATTERN, "OTHER-"), 2).await;
    let no_tenant = set_series_next(&f.admin, &request("Nobody Ltd", None, 10)).await;
    let wrong_pattern = set_series_next(&f.admin, &request(ACME, Some("SI-.#####"), 10)).await;
    let theirs = SeriesSetRequest { prefix: "OTHER-".to_owned(), ..request(ACME, None, 10) };
    let not_ours = set_series_next(&f.admin, &theirs).await;
    let in_other = set_series_next(&f.admin, &request(OTHER, None, 10)).await;
    let held = (current(&f.db.pool, (f.acme, PATTERN)).await, audit_rows(&f.db.pool).await);
    f.finish().await;

    assert!(matches!(no_tenant, Err(AdminError::UnknownTenant(ref name)) if name == "Nobody Ltd"));
    let error = wrong_pattern.unwrap_err();
    assert_eq!(
        error.to_string(),
        "the tenant \"Acme Ltd\" has no numbering series counter for the prefix \"SINV-2026-\" of \
         the series \"SI-.#####\"; a counter is made when the first record is named from it, and \
         `series list` shows those there are; nothing changed"
    );
    assert!(matches!(not_ours, Err(AdminError::UnknownSeries { .. })), "{not_ours:?}");
    assert!(matches!(in_other, Err(AdminError::UnknownSeries { .. })), "{in_other:?}");
    assert_eq!(held, (3, Vec::new()));
}

#[tokio::test]
async fn a_prefix_two_patterns_share_needs_the_pattern() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    f.take(f.acme, (SHORT_PATTERN, PREFIX), 7).await;
    let ambiguous = set_series_next(&f.admin, &request(ACME, None, 100)).await;
    let named = set_series_next(&f.admin, &request(ACME, Some(PATTERN), 100)).await.unwrap();
    let long = current(&f.db.pool, (f.acme, PATTERN)).await;
    let short = current(&f.db.pool, (f.acme, SHORT_PATTERN)).await;
    f.finish().await;

    let Err(AdminError::AmbiguousSeries { prefix, count }) = ambiguous else {
        panic!("not refused as ambiguous: {ambiguous:?}");
    };
    assert_eq!((prefix.as_str(), count), (PREFIX, 2));
    assert!(named.changed);
    assert_eq!((long, short), (99, 7), "only the counter named moved");
}

#[tokio::test]
async fn a_set_waits_for_a_create_holding_the_counter_and_counts_from_where_it_ended() {
    let f = Fixture::new().await;
    f.take(f.acme, (PATTERN, PREFIX), 3).await;
    let mut create = f.connect().await;
    let mut tx = begin_create(&mut create, f.acme).await;
    let taken = next_number(&mut tx, (f.acme, PATTERN, PREFIX)).await.expect("a number");
    // The set asks for 10 while the create holds 4 uncommitted: it waits on the counter's row.
    let admin = f.admin.clone();
    let setting =
        tokio::spawn(async move { set_series_next(&admin, &request(ACME, None, 10)).await });
    wait_for_a_lock_wait(&f.db.pool).await;
    tx.commit().await.expect("commit the create");
    let set = setting.await.expect("the set ran to the end").unwrap();
    // Asked for 4, the number the create took, it is refused.
    let refused = set_series_next(&f.admin, &request(ACME, None, 4)).await;
    let after = f.take(f.acme, (PATTERN, PREFIX), 1).await;
    let rows = audit_rows(&f.db.pool).await;
    let acme = f.acme;
    create.close().await.expect("close");
    f.finish().await;

    assert_eq!(taken, 4);
    assert!(set.changed);
    assert_eq!(set.from, 4, "the set read the counter once the create had committed");
    assert!(matches!(refused, Err(AdminError::SeriesBelowUsed { last_given: 9, .. })));
    assert_eq!(after, 10);
    assert_eq!(rows, [set_row(acme, 4, 9)]);
}
