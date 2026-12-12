// SPDX-License-Identifier: AGPL-3.0-only
//! The consumer of erpcraft-files' sweep queue: deleting an attachment, or a record with
//! attachments, queues the content its rows named (`attachment_sweep_queue`), and
//! `AttachmentService::sweep` removes the content no row of its tenant needs any more.
//!
//! - After each request whose transaction deleted an attachment or a record commits, the server
//!   hands a sweep to a detached task ([`sweep_after_write`]) and answers without waiting for it.
//!   The task runs to its end on its own: nothing drops it part way, because a sweep dropped
//!   while the store removes a content would release that content's lock (its transaction rolls
//!   back) while the removal may still be running on a blocking thread, and an upload of the
//!   same content could then find it, skip storing it, commit, and lose it. It is bounded by
//!   [`SWEEP_LIMIT`] contents only. Its failures are logged at WARN with the request id; the
//!   request was answered already and the content stays queued.
//! - [`DetachedSweeps`] counts the sweeps running, so a test (or a shutdown) can wait for them
//!   to end (`AppState::attachment_sweeps_settled`) without guessing at a time.
//! - The clean-up job sweeps on its schedule ([`sweep_on_schedule`]), asking the job's stop
//!   signal before each content, and takes what a request's sweep left: a failure, a content an
//!   upload held or a delete still in progress (`busy`), a backlog.
//!
//! Each sweep takes at most [`SWEEP_LIMIT`] queued contents, oldest first, every tenant's.

use std::sync::Arc;

use erpcraft_files::{FileError, SweepReport};
use sqlx::postgres::PgPool;
use tokio::sync::watch;

use super::service::Attachments;
use crate::app::AppState;
use crate::edge::RequestId;

/// Queued contents one sweep takes at most.
pub(crate) const SWEEP_LIMIT: i64 = 1000;

/// The sweeps after a delete still running, counted so they can be waited for.
#[derive(Debug)]
pub(crate) struct DetachedSweeps {
    running: Arc<watch::Sender<usize>>,
}

impl DetachedSweeps {
    /// None running.
    pub(crate) fn new() -> Self {
        Self { running: Arc::new(watch::channel(0).0) }
    }

    /// Counts one more sweep running, until the guard returned is dropped.
    fn begin(&self) -> Running {
        self.running.send_modify(|running| *running = running.saturating_add(1));
        Running(Arc::clone(&self.running))
    }

    /// Waits until no sweep after a delete is running (at once if none is).
    pub(crate) async fn settled(&self) {
        let mut running = self.running.subscribe();
        // The sender lives as long as `self`, so the wait ends only when the count is 0.
        drop(running.wait_for(|running| *running == 0).await);
    }
}

/// One sweep counted as running while this lives.
struct Running(Arc<watch::Sender<usize>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.send_modify(|running| *running = running.saturating_sub(1));
    }
}

/// Hands a sweep to a detached task after a request's transaction deleted attachments or a
/// record and committed, and returns at once; does nothing without an attachment service.
/// The task logs its outcome with `request_id` and never fails anything.
pub(crate) fn sweep_after_write(state: &AppState, request_id: &RequestId) {
    let Some(files) = state.shared_attachments() else { return };
    let running = state.detached_sweeps().begin();
    let pool = state.pool().clone();
    let request_id = request_id.as_str().to_owned();
    // Detached on purpose: the sweep runs to its end whatever happens to the request.
    drop(tokio::spawn(async move {
        let outcome = files.sweep(&pool, SWEEP_LIMIT).await;
        log_after_write(outcome, &request_id);
        drop(running);
    }));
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
