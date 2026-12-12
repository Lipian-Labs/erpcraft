// SPDX-License-Identifier: AGPL-3.0-only
//! [`CleanupJob`]: the background task that runs the clean-up (`super::sweep`) every
//! [`CleanupConfig::interval`], started with the app state on the current Tokio runtime.
//!
//! - The first run is one interval after start, so a server that starts and stops at once
//!   deletes nothing, and tests are not raced by it.
//! - A run that fails is logged and the next one comes an interval later; the task never
//!   panics.
//! - It ends when [`CleanupJob::stop`] is called, when the job (and so the app state) is
//!   dropped, or when the pool is closed. A stop during a run lets the statement in progress
//!   finish and starts no other: the run asks before each statement after its first. A run in progress when the runtime shuts down is
//!   dropped where it waits: each batch is its own statement, so at most that batch is undone.
//!
//! Every server process runs its own job over the same tables. Two at once delete different
//! rows or wait on each other's row locks and find the rows gone; nothing is deleted twice or
//! wrongly.

use sqlx::postgres::PgPool;
use tokio::sync::watch;

use super::sweep::run_once;
use crate::app::StartError;
use crate::config::CleanupConfig;

/// The clean-up task's handle: stopping it, or dropping it, ends the task.
#[derive(Debug)]
pub(crate) struct CleanupJob {
    stop: watch::Sender<bool>,
}

impl CleanupJob {
    /// Starts the task over `pool` with `config` on the current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError::NoRuntime`] outside a Tokio runtime.
    pub(crate) fn start(pool: PgPool, config: &CleanupConfig) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(StartError::NoRuntime)?;
        let (stop, stopped) = watch::channel(false);
        // Detached: the task ends by itself on stop, when this handle is dropped, or when the
        // pool is closed.
        drop(runtime.spawn(run(pool, config.clone(), stopped)));
        Ok(Self { stop })
    }

    /// Ends the task: a run in progress finishes its current statement, and no run follows.
    pub(crate) fn stop(&self) {
        self.stop.send_replace(true);
    }
}

/// Waits an interval, runs, and again, until the task must end.
async fn run(pool: PgPool, config: CleanupConfig, mut stopped: watch::Receiver<bool>) {
    while pause(&pool, &mut stopped, &config).await {
        match run_once(&pool, &config, || stopping(&stopped)).await {
            Ok(swept) => {
                tracing::debug!(keys = swept.keys, windows = swept.windows, "clean-up ran");
            }
            Err(error) if error.is_pool_closed() => return,
            Err(error) => {
                let error: &(dyn std::error::Error + 'static) = &error;
                tracing::warn!(error, "the clean-up failed; it runs again after the interval");
            }
        }
    }
}

/// Waits one interval; `false` instead when the task must end first (stopped, its handle
/// dropped, or the pool closed).
async fn pause(pool: &PgPool, stopped: &mut watch::Receiver<bool>, config: &CleanupConfig) -> bool {
    if *stopped.borrow() || pool.is_closed() {
        return false;
    }
    tokio::select! {
        changed = stopped.changed() => changed.is_ok() && !*stopped.borrow(),
        () = pool.close_event() => false,
        () = tokio::time::sleep(config.interval) => true,
    }
}

/// Whether the job must end: stopped, or its handle dropped.
fn stopping(stopped: &watch::Receiver<bool>) -> bool {
    *stopped.borrow() || stopped.has_changed().is_err()
}
