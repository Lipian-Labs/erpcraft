// SPDX-License-Identifier: AGPL-3.0-only
//! The consumer of erpcraft-files' sweep queue: deleting an attachment, or a record with
//! attachments, queues the content its rows named (`attachment_sweep_queue`), and
//! `AttachmentService::sweep_until` removes the content no row of its tenant needs any more.
//!
//! Every sweep of one app state goes through one [`Sweeps`] (`super::flight`), held by
//! [`DetachedSweeps`], so they are single-flight: at most one pass runs and at most one is owed,
//! whoever asks and however often.
//!
//! - After each request whose transaction deleted an attachment or a record commits, the server
//!   asks for a short pass ([`DetachedSweeps::after_delete`], at most [`AFTER_DELETE_LIMIT`]
//!   contents) and answers without waiting for it. A delete that commits while a pass runs owes
//!   one more pass, so what it queued does not wait for the periodic job.
//! - The clean-up job, after each successful run, and `AppState::run_cleanup_once` ask for a full
//!   pass ([`DetachedSweeps::full`], at most [`SWEEP_LIMIT`] contents) and wait for the pass that
//!   covers them: they join a full pass already running, or are owed one full pass after a short
//!   one; an embedder that retries `run_cleanup_once` while one runs waits for that one.
//! - The passes run on one task of their own, started by whoever asks while none runs, which
//!   runs them to their end: nothing drops a pass part way, because a sweep dropped while the
//!   store removes a content would release that content's lock (its transaction rolls back)
//!   while the removal may still be running, and an upload of the same content could then find
//!   it, skip storing it, commit, and lose it. A caller that stops waiting leaves the pass
//!   running. Failures are logged at WARN (with the id of the request that started the task,
//!   if one did); the content stays queued for the next pass.
//! - Sweeping is off unless the files configuration switches it on (`ERPCRAFT_FILES_SWEEP=on`,
//!   `FilesConfig::sweep`): off, no pass of any kind runs, no task is spawned, asking for a pass
//!   returns at once, and the queue keeps what deletes put in it for when it is switched on. Until
//!   the store fences its deletes, a store delete that lands after its lock is gone (a database
//!   session lost during it, or a delete the store applies after reporting an error) plus an
//!   upload of identical content before it lands loses that upload's content; off, nothing is
//!   removed.
//! - [`DetachedSweeps::stop`] (from `AppState::stop_cleanup`, and from the clean-up job when the
//!   last app state is dropped) makes every pass stop before its next content, never inside one.
//!   `AppState::attachment_sweeps_settled` waits until no pass runs or is owed, without guessing
//!   at a time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use erpcraft_files::{FileError, SweepReport};
use sqlx::postgres::PgPool;
use tokio::sync::watch;

use super::flight::{Pass, Sweeps};
use super::service::Attachments;
use crate::edge::RequestId;

/// Queued contents a full pass (the clean-up job's, `run_cleanup_once`'s) takes at most.
pub(crate) const SWEEP_LIMIT: i64 = 1000;

/// Queued contents a pass after a delete takes at most: enough for what a few deletes queue,
/// small enough that a backlog is left to the full passes.
pub(crate) const AFTER_DELETE_LIMIT: i64 = 100;

/// The sweeps of one app state; cheap to clone.
#[derive(Clone)]
pub(crate) struct DetachedSweeps {
    shared: Arc<Shared>,
}

/// What every handle shares.
struct Shared {
    state: watch::Sender<Sweeps>,
    /// The attachment service, or `None` when no content store is configured or sweeping is off:
    /// then no pass ever runs.
    files: Option<Arc<Attachments>>,
    pool: PgPool,
    /// Set by [`DetachedSweeps::stop`]: every pass stops before its next content.
    stopping: AtomicBool,
}

impl std::fmt::Debug for DetachedSweeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetachedSweeps").field("state", &*self.shared.state.borrow()).finish()
    }
}

impl DetachedSweeps {
    /// The sweeps over `pool` with `files` when `switched_on` (`FilesConfig::sweep`); none run
    /// without an attachment service or when switched off.
    pub(crate) fn new(pool: PgPool, files: Option<Arc<Attachments>>, switched_on: bool) -> Self {
        let files = files.filter(|_| switched_on);
        let state = watch::channel(Sweeps::default()).0;
        let shared = Shared { state, files, pool, stopping: AtomicBool::new(false) };
        Self { shared: Arc::new(shared) }
    }

    /// After a request's transaction deleted attachments or a record and committed: asks for a
    /// pass after a delete and returns at once.
    pub(crate) fn after_delete(&self, request_id: &RequestId) {
        self.ask(Pass::AfterDelete, Some(request_id.as_str()));
    }

    /// Asks for a full pass and waits until the pass that covers it has ended. Dropping the
    /// future stops the wait, not the pass.
    pub(crate) async fn full(&self) {
        let Some(wait_for) = self.ask(Pass::Full, None) else { return };
        let mut state = self.shared.state.subscribe();
        // The sender lives as long as `self`, so the wait ends only when the pass has.
        drop(state.wait_for(|sweeps| sweeps.done(wait_for)).await);
    }

    /// Makes every pass stop before its next content, from now on.
    pub(crate) fn stop(&self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
    }

    /// Waits until no pass runs or is owed (at once if none is).
    pub(crate) async fn settled(&self) {
        let mut state = self.shared.state.subscribe();
        drop(state.wait_for(Sweeps::settled).await);
    }

    /// Asks for `pass`, starts the task when nothing runs, and gives the number of the pass to
    /// wait for; `None`, touching nothing, without an attachment service or with sweeping off.
    fn ask(&self, pass: Pass, started_by: Option<&str>) -> Option<u64> {
        let files = self.shared.files.clone()?;
        let mut asked = None;
        self.shared.state.send_modify(|sweeps| asked = Some(sweeps.ask(pass)));
        let asked = asked?;
        if let Some(first) = asked.start {
            self.spawn_passes(files, (first, started_by.map(str::to_owned)));
        }
        Some(asked.wait_for)
    }

    /// The task that runs `first` and then every pass owed, to the end.
    fn spawn_passes(&self, files: Arc<Attachments>, (first, started_by): (Pass, Option<String>)) {
        let sweeps = self.clone();
        // Detached on purpose: the passes run to their end whatever happens to who asked.
        drop(tokio::spawn(async move {
            let task = PassesTask(sweeps);
            let mut next = Some(first);
            while let Some(pass) = next {
                task.0.run_pass(&files, (pass, started_by.as_deref())).await;
                next = task.0.finish_pass();
            }
        }));
    }

    /// Runs one pass of size `pass`, stopping before a content once [`DetachedSweeps::stop`]
    /// was called, and logs it.
    async fn run_pass(&self, files: &Attachments, (pass, started_by): (Pass, Option<&str>)) {
        let limit = match pass {
            Pass::AfterDelete => AFTER_DELETE_LIMIT,
            Pass::Full => SWEEP_LIMIT,
        };
        let stop = || self.shared.stopping.load(Ordering::SeqCst);
        let outcome = files.sweep_until(&self.shared.pool, limit, &stop).await;
        log_pass(outcome, (pass, started_by.unwrap_or("-")));
    }

    /// Records that the running pass ended; gives the owed pass, now running.
    fn finish_pass(&self) -> Option<Pass> {
        let mut next = None;
        self.shared.state.send_modify(|sweeps| next = sweeps.finish_pass());
        next
    }
}

/// Held by the task running the passes: if the task panics, nothing counts as running or owed
/// any more and every pass as ended, so the next ask starts a task and no waiter is stuck.
struct PassesTask(DetachedSweeps);

impl Drop for PassesTask {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.shared.state.send_modify(Sweeps::abandon);
        }
    }
}

/// Logs a pass: what it did at debug, a failure at WARN.
fn log_pass(outcome: Result<SweepReport, FileError>, (pass, request_id): (Pass, &str)) {
    let pass = match pass {
        Pass::AfterDelete => "after a delete",
        Pass::Full => "full",
    };
    match outcome {
        Ok(report) => {
            let (removed, kept, busy, failed) =
                (report.removed, report.kept, report.busy, report.failed);
            let stopped = report.stopped;
            tracing::debug!(pass, request_id, removed, kept, busy, failed, stopped, "swept");
            if let Some(error) = &report.first_error {
                let error: &(dyn std::error::Error + 'static) = error;
                tracing::warn!(pass, request_id, failed, error, "the sweep left content");
            }
        }
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(pass, request_id, error, "the attachment sweep failed");
        }
    }
}
