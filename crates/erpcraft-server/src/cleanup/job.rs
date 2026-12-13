// SPDX-License-Identifier: AGPL-3.0-only
//! [`CleanupJob`]: the background task that runs the clean-up (`super::sweep`) every
//! [`CleanupConfig::interval`], started with the app state on the current Tokio runtime.
//!
//! - The first run is one interval after start, so a server that starts and stops at once
//!   deletes nothing, and tests are not raced by it.
//! - A run that fails is logged and the next one comes an interval later; the task never
//!   panics.
//! - It ends when [`CleanupJob::stop`] is called, when the job (and so the app state) is
//!   dropped, or when the pool is closed. [`CleanupJob::stop_and_wait`] asks it to stop and
//!   waits until its task has ended (the binary does so at shutdown, so a sweep is not cut off
//!   in the middle of a content when the runtime ends). A stop during a run lets the statement
//!   in progress finish and starts no other: the run asks before each statement after its
//!   first. A run in progress when the runtime shuts down without that wait is dropped where it
//!   waits: each batch is its own statement, so at most that batch is undone.
//!
//! The schedule ([`Schedule`]) knows nothing of the database: it is given the run to repeat and
//! the pool's close event, so its tests drive it with a stand-in run on Tokio's paused clock.
//!
//! Every server process runs its own job over the same tables. Two at once delete different
//! rows or wait on each other's row locks and find the rows gone; nothing is deleted twice or
//! wrongly.
//!
//! When the server has an attachment service, each successful run that was not stopped also
//! asks the app state's sweeps (`crate::attachments`) for a full pass of queued attachment
//! contents (erpcraft-files' `AttachmentService::sweep_until`), the consumer of the queue a
//! deleted record or attachment fills, and waits for it; the server also sweeps after each
//! request that deleted one. The sweeps are single-flight: the job joins a full pass already
//! running, or is owed one after a short pass. `AppState::stop_cleanup` also makes the passes
//! stop before their next content, never inside one, so a stop lets the content being swept
//! finish and starts no other; so does dropping the last app state, which closes this job's stop
//! channel: the job, waiting for a pass or between runs, carries it into the sweeps' stop flag
//! (`until_stopped`) before it ends. With sweeping off (`FilesConfig::sweep`) no pass runs.
//! Sweeps of two servers at once take different contents or skip a busy one (its advisory lock),
//! which the next sweep takes.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use sqlx::postgres::PgPool;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use super::sweep::{CleanupError, CleanupReport, run_once};
use crate::app::StartError;
use crate::attachments::DetachedSweeps;
use crate::config::CleanupConfig;

/// The clean-up task's handle: stopping it, or dropping it, ends the task.
#[derive(Debug)]
pub(crate) struct CleanupJob {
    stop: watch::Sender<bool>,
    /// The task, until someone has waited for it to end.
    task: Mutex<Option<JoinHandle<()>>>,
}

impl CleanupJob {
    /// Starts the task over `pool` with `config` on the current Tokio runtime; each run also
    /// asks `sweeps` for a full pass (nothing without an attachment service) and waits for it.
    ///
    /// # Errors
    /// [`StartError::NoRuntime`] outside a Tokio runtime.
    pub(crate) fn start(
        pool: PgPool,
        config: &CleanupConfig,
        sweeps: DetachedSweeps,
    ) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(StartError::NoRuntime)?;
        let (stop, stopped) = watch::channel(false);
        // The task ends by itself on stop, when this handle is dropped, or when the pool is
        // closed; its handle is kept only to wait for that.
        let task = runtime.spawn(run(pool, config.clone(), (stopped, sweeps)));
        Ok(Self { stop, task: Mutex::new(Some(task)) })
    }

    /// Asks the task to end and returns at once: a run in progress finishes its current
    /// statement (in the sweep, its current content), and no run follows.
    pub(crate) fn stop(&self) {
        self.stop.send_replace(true);
    }

    /// Asks the task to end, as [`CleanupJob::stop`], and waits until it has: a run in progress
    /// finishes its current statement or, in the sweep, its current content. A second caller
    /// waits for the first, then returns. If the caller stops waiting (its future dropped), the
    /// task goes on and a later call waits for it again.
    pub(crate) async fn stop_and_wait(&self) {
        self.stop();
        let mut task = self.task.lock().await;
        let Some(running) = task.as_mut() else { return };
        if let Err(error) = running.await {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(error, "the clean-up job's task ended abnormally");
        }
        *task = None;
    }
}

/// The task: the clean-up of `pool` on `config`'s schedule, then the attachment sweep (when
/// there is an attachment service) unless the run failed or the job was stopped meanwhile. A
/// failed sweep is logged where it runs (`crate::attachments`) and does not fail the run.
async fn run(
    pool: PgPool,
    config: CleanupConfig,
    (stopped, sweeps): (watch::Receiver<bool>, DetachedSweeps),
) {
    let closed = pool.close_event();
    let owner = stopped.clone();
    let (pool, config, sweeps) = (&pool, &config, &sweeps);
    let sweep = move |stopped: watch::Receiver<bool>| async move {
        let report = run_once(pool, config, || stopping(&stopped)).await;
        if report.is_ok() && !stopping(&stopped) {
            until_stopped(sweeps.full(), stopped, || sweeps.stop()).await;
        }
        report
    };
    Schedule { interval: config.interval, stopped, closed, run: sweep }.drive().await;
    // Ended by a stop or by the owner's drop: a pass after a delete still running stops too.
    if stopping(&owner) {
        sweeps.stop();
    }
}

/// Waits for `wait` unless the job is stopped or its handle dropped first: then calls `on_stop`
/// and returns without it. Dropping `wait` (a wait for a sweep pass) stops the wait, not the
/// pass; `on_stop` (the sweeps' stop) makes the pass stop before its next content.
async fn until_stopped(
    wait: impl Future<Output = ()>,
    mut stopped: watch::Receiver<bool>,
    on_stop: impl FnOnce(),
) {
    tokio::select! {
        biased;
        () = wait => {}
        // `Ok` once stopped, `Err` once the sender is dropped: either way the job must end.
        _ = stopped.wait_for(|stop| *stop) => on_stop(),
    }
}

/// Whether the job must end: stopped, or its handle dropped.
fn stopping(stopped: &watch::Receiver<bool>) -> bool {
    *stopped.borrow() || stopped.has_changed().is_err()
}

/// Repeats `run` every `interval` until `stopped` says so, its sender is dropped, `closed`
/// completes, or a run finds the pool closed.
struct Schedule<C, R> {
    /// The wait before each run, the first included.
    interval: Duration,
    /// `true` once the job is stopped.
    stopped: watch::Receiver<bool>,
    /// Completes when the pool closes.
    closed: C,
    /// One run, given the stop signal to check between its statements.
    run: R,
}

impl<C, R, F> Schedule<C, R>
where
    C: Future<Output = ()>,
    R: FnMut(watch::Receiver<bool>) -> F,
    F: Future<Output = Result<CleanupReport, CleanupError>>,
{
    /// Waits an interval, runs, and again, until the task must end.
    async fn drive(self) {
        let Self { interval, mut stopped, closed, mut run } = self;
        let mut closed = std::pin::pin!(closed);
        while pause(&mut stopped, closed.as_mut(), interval).await {
            match run(stopped.clone()).await {
                Ok(report) => {
                    tracing::debug!(keys = report.keys, windows = report.windows, "clean-up ran");
                }
                Err(error) if error.is_pool_closed() => return,
                Err(error) => {
                    let error: &(dyn std::error::Error + 'static) = &error;
                    tracing::warn!(error, "the clean-up failed; it runs again after the interval");
                }
            }
        }
    }
}

/// Waits one interval; `false` instead when the task must end first (stopped, its handle
/// dropped, or the pool closed). An end already due wins over the interval.
async fn pause<C: Future<Output = ()>>(
    stopped: &mut watch::Receiver<bool>,
    closed: Pin<&mut C>,
    interval: Duration,
) -> bool {
    if *stopped.borrow() {
        return false;
    }
    tokio::select! {
        biased;
        () = closed => false,
        changed = stopped.changed() => changed.is_ok() && !*stopped.borrow(),
        () = tokio::time::sleep(interval) => true,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::future::{pending, ready};

    use tokio::time::Instant;

    use super::*;

    /// The interval the tests schedule with; Tokio's paused clock skips the waits.
    const INTERVAL: Duration = Duration::from_secs(300);
    /// The timer's resolution: a sleep may end up to this much after its deadline.
    const TICK: Duration = Duration::from_millis(1);
    /// Runs the first test lets happen.
    const RUNS: u32 = 3;

    /// A run that only reports success.
    fn done() -> Result<CleanupReport, CleanupError> {
        Ok(CleanupReport::default())
    }

    #[tokio::test(start_paused = true)]
    async fn runs_come_one_interval_apart_the_first_one_interval_after_start() {
        let (_stop, stopped) = watch::channel(false);
        let start = Instant::now();
        let runs = RefCell::new(Vec::new());
        let run = |_: watch::Receiver<bool>| {
            let mut runs = runs.borrow_mut();
            runs.push(Instant::now().duration_since(start));
            // The last run finds the pool closed, which ends the schedule.
            if runs.len() < RUNS as usize {
                ready(done())
            } else {
                ready(Err(CleanupError::RateLimitWindows(sqlx::Error::PoolClosed)))
            }
        };
        Schedule { interval: INTERVAL, stopped, closed: pending(), run }.drive().await;
        let runs = runs.into_inner();
        assert_eq!(runs.len(), RUNS as usize);
        for (n, elapsed) in (1..=RUNS).zip(runs) {
            let due = INTERVAL.checked_mul(n).unwrap();
            assert!(elapsed >= due && elapsed.saturating_sub(due) <= TICK, "{n}: {elapsed:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_run_is_followed_by_the_next() {
        let (stop, stopped) = watch::channel(false);
        let calls = RefCell::new(0_u32);
        let run = |_: watch::Receiver<bool>| {
            let mut count = calls.borrow_mut();
            *count = count.saturating_add(1);
            if *count >= 2 {
                stop.send(true).unwrap();
            }
            ready(Err(CleanupError::IdempotencyKeys(sqlx::Error::PoolTimedOut)))
        };
        Schedule { interval: INTERVAL, stopped, closed: pending(), run }.drive().await;
        assert_eq!(calls.into_inner(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_during_a_run_reaches_the_run_and_no_run_follows() {
        let (stop, stopped) = watch::channel(false);
        let seen = RefCell::new(Vec::new());
        let run = |during: watch::Receiver<bool>| {
            seen.borrow_mut().push(stopping(&during));
            stop.send(true).unwrap();
            seen.borrow_mut().push(stopping(&during));
            ready(done())
        };
        Schedule { interval: INTERVAL, stopped, closed: pending(), run }.drive().await;
        assert_eq!(seen.into_inner(), [false, true]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_before_the_first_interval_means_no_run() {
        let (stop, stopped) = watch::channel(false);
        stop.send(true).unwrap();
        let calls = RefCell::new(0_u32);
        let run = |_: watch::Receiver<bool>| {
            *calls.borrow_mut() = 1;
            ready(done())
        };
        Schedule { interval: INTERVAL, stopped, closed: pending(), run }.drive().await;
        assert_eq!(calls.into_inner(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_handle_or_a_closed_pool_ends_the_schedule_with_no_run() {
        let calls = RefCell::new(0_u32);
        let run = |_: watch::Receiver<bool>| {
            *calls.borrow_mut() = 1;
            ready(done())
        };
        let (stop, stopped) = watch::channel(false);
        drop(stop);
        Schedule { interval: INTERVAL, stopped, closed: pending(), run }.drive().await;
        let (_stop, stopped) = watch::channel(false);
        Schedule { interval: INTERVAL, stopped, closed: ready(()), run }.drive().await;
        assert_eq!(calls.into_inner(), 0);
    }

    #[test]
    fn a_dropped_handle_counts_as_a_stop_during_a_run() {
        let (stop, stopped) = watch::channel(false);
        assert!(!stopping(&stopped));
        drop(stop);
        assert!(stopping(&stopped));
    }

    /// Runs [`until_stopped`] over `wait` and says whether it called `on_stop`.
    async fn stopped_while(wait: impl Future<Output = ()>, stopped: watch::Receiver<bool>) -> bool {
        let called = std::cell::Cell::new(false);
        until_stopped(wait, stopped, || called.set(true)).await;
        called.get()
    }

    #[tokio::test]
    async fn the_owners_drop_during_a_wait_for_a_pass_stops_the_pass() {
        let (stop, stopped) = watch::channel(false);
        drop(stop);
        assert!(stopped_while(pending(), stopped).await);
    }

    #[tokio::test]
    async fn a_stop_during_a_wait_for_a_pass_stops_the_pass() {
        let (stop, stopped) = watch::channel(false);
        stop.send(true).unwrap();
        assert!(stopped_while(pending(), stopped).await);
    }

    #[tokio::test]
    async fn a_pass_that_ends_while_the_job_runs_is_not_stopped() {
        let (_stop, stopped) = watch::channel(false);
        assert!(!stopped_while(ready(()), stopped).await);
    }
}
