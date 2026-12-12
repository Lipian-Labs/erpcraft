// SPDX-License-Identifier: AGPL-3.0-only
//! The consumer of erpcraft-files' sweep queue: deleting an attachment, or a record with
//! attachments, queues the content its rows named (`attachment_sweep_queue`), and
//! `AttachmentService::sweep` removes the content no row of its tenant needs any more.
//!
//! - After each request whose transaction deleted an attachment or a record commits, the server
//!   asks for a sweep on a task of its own ([`sweep_after_write`]) and answers without waiting
//!   for it. The task runs to its end on its own: nothing drops it part way, because a sweep
//!   dropped while the store removes a content would release that content's lock (its
//!   transaction rolls back) while the removal may still be running, and an upload of the same
//!   content could then find it, skip storing it, commit, and lose it. That sweep is
//!   single-flight (`super::flight`): at most one runs, a delete that commits meanwhile makes it
//!   take one more pass, and nothing else is started. Each pass takes at most
//!   [`AFTER_DELETE_LIMIT`] contents. Its failures are logged at WARN with the id of the request
//!   that started the task; the request was answered already and the content stays queued.
//! - [`sweep_now`] (`AppState::run_cleanup_once`) runs a sweep on a task of its own too and waits
//!   for it, so a caller that stops waiting does not cut the sweep short.
//! - [`DetachedSweeps`] keeps the state of those tasks, so a test or a shutdown can wait until
//!   none is running or owed (`AppState::attachment_sweeps_settled`) without guessing at a time.
//! - The clean-up job sweeps on its schedule ([`sweep_on_schedule`], at most [`SWEEP_LIMIT`]
//!   contents), asking the job's stop signal before each content, and takes what a request's
//!   sweep left: a failure, a content an upload held or a delete still in progress (`busy`), a
//!   backlog. The binary waits for the job's task to end at shutdown.

use std::sync::Arc;

use erpcraft_files::{FileError, SweepReport};
use sqlx::postgres::PgPool;
use tokio::sync::watch;

use super::flight::Sweeps;
use super::service::Attachments;
use crate::app::AppState;
use crate::edge::RequestId;

/// Queued contents the clean-up job's sweep (and [`sweep_now`]) takes at most.
pub(crate) const SWEEP_LIMIT: i64 = 1000;

/// Queued contents one pass of the sweep after a delete takes at most: enough for what a few
/// deletes queue, small enough that a backlog is left to the periodic job.
pub(crate) const AFTER_DELETE_LIMIT: i64 = 100;

/// The sweeps this server runs on tasks of their own, running or owed; cheap to clone.
#[derive(Debug, Clone)]
pub(crate) struct DetachedSweeps {
    state: Arc<watch::Sender<Sweeps>>,
}

impl DetachedSweeps {
    /// None running.
    pub(crate) fn new() -> Self {
        Self { state: Arc::new(watch::channel(Sweeps::default()).0) }
    }

    /// Applies `change` to the state, telling the waiters.
    fn apply(&self, change: impl FnOnce(&mut Sweeps)) {
        self.state.send_modify(change);
    }

    /// Applies `change` to the state and gives its answer, telling the waiters.
    fn decide(&self, change: impl FnOnce(&mut Sweeps) -> bool) -> bool {
        let mut answer = false;
        self.state.send_modify(|sweeps| answer = change(sweeps));
        answer
    }

    /// Waits until no sweep is running or owed (at once if none is).
    pub(crate) async fn settled(&self) {
        let mut state = self.state.subscribe();
        // The sender lives as long as `self`, so the wait ends only when the state is settled.
        drop(state.wait_for(Sweeps::settled).await);
    }
}

/// Held by the task of the sweep after a delete: if the task panics, the sweep no longer counts
/// as running, so the next delete starts one and the waiters are not stuck.
struct AfterDeleteTask(DetachedSweeps);

impl Drop for AfterDeleteTask {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.apply(Sweeps::abandon);
        }
    }
}

/// Counts one other sweep running while it lives.
struct OtherSweep(DetachedSweeps);

impl OtherSweep {
    fn begin(sweeps: &DetachedSweeps) -> Self {
        sweeps.apply(Sweeps::begin_other);
        Self(sweeps.clone())
    }
}

impl Drop for OtherSweep {
    fn drop(&mut self) {
        self.0.apply(Sweeps::end_other);
    }
}

/// After a request's transaction deleted attachments or a record and committed: starts the
/// sweep after a delete on a task of its own, or, if one is running, marks it to take one more
/// pass; returns at once. Does nothing without an attachment service. The task logs each pass
/// with `request_id` (the request that started it) and never fails anything.
pub(crate) fn sweep_after_write(state: &AppState, request_id: &RequestId) {
    let Some(files) = state.shared_attachments() else { return };
    let sweeps = state.detached_sweeps().clone();
    if !sweeps.decide(Sweeps::request) {
        return;
    }
    let pool = state.pool().clone();
    let request_id = request_id.as_str().to_owned();
    // Detached on purpose: the sweep runs to its end whatever happens to the request.
    drop(tokio::spawn(async move {
        let task = AfterDeleteTask(sweeps);
        loop {
            let outcome = files.sweep(&pool, AFTER_DELETE_LIMIT).await;
            log_after_write(outcome, &request_id);
            if !task.0.decide(Sweeps::finish_pass) {
                break;
            }
        }
    }));
}

/// Runs the clean-up job's sweep once, at most [`SWEEP_LIMIT`] contents, on a task of its own
/// counted in [`DetachedSweeps`], and waits for it. A caller that stops waiting (its future
/// dropped or timed out) leaves the sweep running to its end. Does nothing without an attachment
/// service; never fails (failures are logged at WARN).
pub(crate) async fn sweep_now(state: &AppState) {
    let Some(files) = state.shared_attachments() else { return };
    let counted = OtherSweep::begin(state.detached_sweeps());
    let pool = state.pool().clone();
    let task = tokio::spawn(async move {
        sweep_on_schedule(&files, &pool, &|| false).await;
        drop(counted);
    });
    if let Err(error) = task.await {
        let error: &(dyn std::error::Error + 'static) = &error;
        tracing::warn!(error, "the attachment sweep's task ended abnormally");
    }
}

/// Logs a sweep after a delete: what it did at debug, a failure at WARN.
fn log_after_write(outcome: Result<SweepReport, FileError>, request_id: &str) {
    match outcome {
        Ok(report) => {
            let (removed, kept, busy, failed) =
                (report.removed, report.kept, report.busy, report.failed);
            tracing::debug!(request_id, removed, kept, busy, failed, "swept after a delete");
            if let Some(error) = &report.first_error {
                let error: &(dyn std::error::Error + 'static) = error;
                tracing::warn!(request_id, failed, error, "the sweep after a delete left content");
            }
        }
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(request_id, error, "the attachment sweep after a delete failed");
        }
    }
}

/// The clean-up job's sweep, asking `stop` before each content (a content whose sweep has begun
/// is finished). Never fails: a failure is logged at WARN, and the next run tries again.
pub(crate) async fn sweep_on_schedule(
    files: &Attachments,
    pool: &PgPool,
    stop: &(dyn Fn() -> bool + Sync),
) {
    match files.sweep_until(pool, SWEEP_LIMIT, stop).await {
        Ok(report) => {
            let (removed, kept, busy, failed) =
                (report.removed, report.kept, report.busy, report.failed);
            let stopped = report.stopped;
            tracing::debug!(removed, kept, busy, failed, stopped, "the clean-up swept content");
            if let Some(error) = &report.first_error {
                let error: &(dyn std::error::Error + 'static) = error;
                tracing::warn!(failed, error, "the clean-up's sweep left content; it tries again");
            }
        }
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(error, "the attachment sweep failed; it runs again after the interval");
        }
    }
}
