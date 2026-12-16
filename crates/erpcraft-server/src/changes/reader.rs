// SPDX-License-Identifier: AGPL-3.0-only
//! The reader: one background task per server process that reads the released audit rows after
//! its position, for every tenant, a page at a time, and sends each to every connection.
//!
//! - It wakes on a notification on `erpcraft_changes`, which a statement trigger on `audit_log`
//!   sends when an inserting transaction commits, through a connection of its own
//!   (`PgListener`). That connection comes from a pool of one beside the application's, never
//!   from the application's pool: held for good, it would take one of the requests'
//!   connections, and with `ERPCRAFT_DATABASE_MAX_CONNECTIONS=1` the only one.
//! - It also reads every [`FeedConfig::fallback_poll`] (a notification lost while the listening
//!   connection was down), and every [`FeedConfig::held_back_poll`] while rows are held back by
//!   an older transaction still running (that transaction's end sends no notification unless
//!   it wrote an audit row itself).
//! - A lost listening connection is opened again with a growing wait, and the audit log is read
//!   at once, so nothing that committed meanwhile is missed. The reader never panics; a query
//!   that fails is logged and tried again after the same wait.
//! - It ends on shutdown, when the feed is dropped, or when the application's pool is closed;
//!   then it closes the listener's pool.
//!
//! Every server process runs its own reader over the same table, so a change made through any
//! process reaches the connections of every process.
//!
//! Row-level security (#21) hides every tenant's audit rows from a transaction that set no
//! tenant, so the reader reads through the owner's functions for every tenant
//! (`source::AllTenants`), on the pool with no tenant set; each connection then sends a row only
//! to subscriptions of the row's tenant, and checks it in a transaction for that tenant.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::{PgListener, PgPool, PgPoolOptions};
use tokio::sync::{broadcast, watch};

use super::cursor::Position;
use super::row::{FeedRow, parse_row, position_of};
use super::source::{AllTenants, any_after, frontier, released_all};
use crate::config::FeedConfig;

/// The channel the audit log's trigger notifies.
pub(crate) const CHANNEL: &str = "erpcraft_changes";

/// Rows read per query.
const PAGE_ROWS: u32 = 500;

/// The first wait after a failure; each further failure doubles it.
const FIRST_BACKOFF: Duration = Duration::from_millis(250);

/// The longest wait after failures.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Everything the reader task owns.
pub(crate) struct Reader {
    pool: PgPool,
    /// The listener's own pool of one connection (see the module docs).
    listen_pool: PgPool,
    events: broadcast::Sender<Arc<FeedRow>>,
    position: watch::Sender<Option<Position>>,
    stop: watch::Receiver<bool>,
    fallback_poll: Duration,
    held_back_poll: Duration,
}

/// What a round of reading found.
enum Round {
    /// Every released row was read and none is held back.
    Done,
    /// Every released row was read; some committed row is held back.
    HeldBack,
    /// A query failed.
    Failed,
    /// The pool is closed: the reader ends.
    Closed,
}

/// Why the reader woke.
enum Wake {
    /// A notification, or the wait ran out: read.
    Read,
    /// The listening connection was lost: open it again, then read.
    Lost,
    /// Shutdown, or the pool closed: end.
    Stop,
}

/// A growing wait between failed attempts.
struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Self(FIRST_BACKOFF)
    }

    /// The wait to use now; the next one is twice as long, up to [`MAX_BACKOFF`].
    fn next(&mut self) -> Duration {
        let now = self.0;
        self.0 = self.0.saturating_mul(2).min(MAX_BACKOFF);
        now
    }

    fn reset(&mut self) {
        self.0 = FIRST_BACKOFF;
    }
}

impl Reader {
    /// The reader over `pool`, sending rows on `events` and its position on `position`, ending
    /// when `stop` turns `true` or its sender is dropped.
    pub(crate) fn new(
        pool: PgPool,
        (events, position): (broadcast::Sender<Arc<FeedRow>>, watch::Sender<Option<Position>>),
        (stop, config): (watch::Receiver<bool>, &FeedConfig),
    ) -> Self {
        Self {
            listen_pool: listener_pool(&pool),
            pool,
            events,
            position,
            stop,
            fallback_poll: config.fallback_poll,
            held_back_poll: config.held_back_poll,
        }
    }

    fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    /// Waits `delay`, or less on shutdown or when the application's pool closes; `false` then.
    async fn pause(&mut self, delay: Duration) -> bool {
        tokio::select! {
            changed = self.stop.changed() => changed.is_ok() && !self.stopping(),
            () = self.pool.close_event() => false,
            () = tokio::time::sleep(delay) => true,
        }
    }
}

/// A pool of one connection for the listener, to the same database as `pool`, as the same
/// user, with the same settings, opened when first used. No lifetime or idle limit: the
/// listener holds its connection for good, and a lost one is replaced by the reader.
fn listener_pool(pool: &PgPool) -> PgPool {
    PgPoolOptions::new()
        .max_connections(1)
        .min_connections(0)
        .acquire_timeout(pool.options().get_acquire_timeout())
        .max_lifetime(None)
        .idle_timeout(None)
        .connect_lazy_with((*pool.connect_options()).clone())
}

/// The reader task: reads until it ends, then closes the listener's pool.
pub(crate) async fn run(mut reader: Reader) {
    read_until_stopped(&mut reader).await;
    // The listener was dropped on the way out, so its connection is back in the pool.
    reader.listen_pool.close().await;
}

/// The starting position, then rounds of reading and waiting until the reader must end.
async fn read_until_stopped(reader: &mut Reader) {
    let Some(mut position) = start_position(reader).await else { return };
    let mut listener: Option<PgListener> = None;
    let mut backoff = Backoff::new();
    while !reader.stopping() {
        if listener.is_none() {
            listener = listen(&reader.listen_pool).await;
        }
        let delay = match read_round(reader, &mut position).await {
            Round::Closed => return,
            Round::Failed => backoff.next(),
            Round::HeldBack => reader.held_back_poll,
            Round::Done => reader.fallback_poll,
        };
        let delay = if listener.is_some() { delay } else { delay.min(backoff.next()) };
        match wait(reader, listener.as_mut(), delay).await {
            Wake::Stop => return,
            Wake::Lost => listener = None,
            Wake::Read => {
                if listener.is_some() {
                    backoff.reset();
                }
            }
        }
    }
}

/// The feed's position at start: the newest released row, so the feed begins with what
/// commits from now on. Retried until it is read; `None` if the reader must end first.
async fn start_position(reader: &mut Reader) -> Option<Position> {
    let mut backoff = Backoff::new();
    loop {
        match frontier(&reader.pool).await {
            Ok(position) => {
                reader.position.send_replace(Some(position));
                return Some(position);
            }
            Err(sqlx::Error::PoolClosed) => return None,
            Err(error) => {
                let error: &(dyn std::error::Error + 'static) = &error;
                tracing::warn!(error, "the change feed could not read its starting position");
            }
        }
        let delay = backoff.next();
        if !reader.pause(delay).await {
            return None;
        }
    }
}

/// A listening connection on [`CHANNEL`] from `pool` (the listener's own), or `None` (logged)
/// if it can't be opened now.
async fn listen(pool: &PgPool) -> Option<PgListener> {
    let opened = async {
        let mut listener = PgListener::connect_with(pool).await?;
        // A lost connection is reported (`Ok(None)`) instead of reopened inside `try_recv`, so
        // the reader reopens it with its own growing wait and reads at once.
        listener.eager_reconnect(false);
        listener.listen(CHANNEL).await?;
        Ok::<_, sqlx::Error>(listener)
    };
    match opened.await {
        Ok(listener) => Some(listener),
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(error, "the change feed could not listen for changes");
            None
        }
    }
}

/// Reads every released row after `position`, sends each, and moves `position` past it.
async fn read_round(reader: &Reader, position: &mut Position) -> Round {
    loop {
        let slice = AllTenants { after: *position, limit: PAGE_ROWS };
        let rows = match released_all(&reader.pool, slice).await {
            Ok(rows) => rows,
            Err(error) => return failed(&error),
        };
        let full = u32::try_from(rows.len()).is_ok_and(|count| count >= PAGE_ROWS);
        for raw in rows {
            *position = position_of(&raw);
            publish(reader, *position, raw);
        }
        if !full {
            break;
        }
    }
    match any_after(&reader.pool, *position).await {
        Ok(true) => Round::HeldBack,
        Ok(false) => Round::Done,
        Err(error) => failed(&error),
    }
}

/// Publishes `position`, then sends the row read there (one that can't be read is logged and
/// stepped over). The position goes first: see the module `hub`.
fn publish(reader: &Reader, position: Position, raw: super::row::RawRow) {
    reader.position.send_replace(Some(position));
    match parse_row(raw) {
        Ok(row) => {
            // An error only means no connection is listening right now: nothing to deliver.
            if reader.events.send(Arc::new(row)).is_err() {
                tracing::trace!(%position, "no change-feed connection to deliver to");
            }
        }
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::error!(error, %position, "an audit row could not be read; skipped");
        }
    }
}

/// The round's outcome for a failed query, logged unless the pool is closed.
fn failed(error: &sqlx::Error) -> Round {
    if matches!(error, sqlx::Error::PoolClosed) {
        return Round::Closed;
    }
    let error: &(dyn std::error::Error + 'static) = error;
    tracing::warn!(error, "the change feed could not read the audit log");
    Round::Failed
}

/// Waits for a notification, `delay`, shutdown or the application's pool closing, whichever
/// comes first.
async fn wait(reader: &mut Reader, listener: Option<&mut PgListener>, delay: Duration) -> Wake {
    let Some(listener) = listener else {
        return if reader.pause(delay).await { Wake::Read } else { Wake::Stop };
    };
    let woke = tokio::select! {
        changed = reader.stop.changed() => {
            if changed.is_ok() && !*reader.stop.borrow() { Wake::Read } else { Wake::Stop }
        }
        () = reader.pool.close_event() => Wake::Stop,
        () = tokio::time::sleep(delay) => Wake::Read,
        received = listener.try_recv() => match received {
            Ok(Some(_)) => Wake::Read,
            Ok(None) => Wake::Lost,
            Err(sqlx::Error::PoolClosed) => Wake::Stop,
            Err(error) => {
                let error: &(dyn std::error::Error + 'static) = &error;
                tracing::warn!(error, "the change feed's listening connection failed");
                Wake::Lost
            }
        },
    };
    // Notifications that arrived together need one read, not one each.
    while listener.next_buffered().is_some() {}
    woke
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_after_failures_doubles_up_to_its_cap_and_starts_over_on_reset() {
        let mut backoff = Backoff::new();
        let waits: Vec<u128> = (0..9).map(|_| backoff.next().as_millis()).collect();
        assert_eq!(waits, [250, 500, 1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]);
        backoff.reset();
        assert_eq!(backoff.next(), Duration::from_millis(250));
    }
}
