// SPDX-License-Identifier: AGPL-3.0-only
//! The consumer of erpcraft-files' sweep queue: deleting an attachment, or a record with
//! attachments, queues the content its rows named (`attachment_sweep_queue`), and
//! `AttachmentService::sweep` removes the content no row of its tenant needs any more.
//!
//! - After each request whose transaction deleted an attachment or a record commits, the server
//!   sweeps ([`sweep_after_write`]), outside that transaction (content is never removed inside a
//!   transaction that may still roll back) and before the answer is sent, for at most
//!   [`AFTER_WRITE_SWEEP_WAIT`]. A failure, or a sweep cut off by that wait, is logged at WARN with
//!   the request id and never fails the request: the content stays queued.
//! - The clean-up job sweeps on its schedule ([`sweep_on_schedule`]), which takes what a request's
//!   sweep left: a failure, a cut-off sweep, a content an upload held (`busy`), a backlog.
//!
//! Each sweep takes at most [`SWEEP_LIMIT`] queued contents, oldest first, every tenant's.

use std::time::Duration;

use sqlx::postgres::PgPool;

use super::service::Attachments;
use crate::app::AppState;
use crate::edge::RequestId;

/// Queued contents one sweep takes at most.
pub(crate) const SWEEP_LIMIT: i64 = 1000;

/// How long a request waits for its sweep before answering anyway; the clean-up job finishes
/// what is left.
pub(crate) const AFTER_WRITE_SWEEP_WAIT: Duration = Duration::from_secs(5);

/// Sweeps after a request's transaction deleted attachments or a record and committed; does
/// nothing without an attachment service. Never fails: a failure is logged at WARN.
pub(crate) async fn sweep_after_write(state: &AppState, request_id: &RequestId) {
    let Some(files) = state.attachments() else { return };
    let request_id = request_id.as_str();
    let sweep = files.sweep(state.pool(), SWEEP_LIMIT);
    match tokio::time::timeout(AFTER_WRITE_SWEEP_WAIT, sweep).await {
        Ok(Ok(report)) => {
            tracing::debug!(request_id, removed = report.removed, kept = report.kept, "swept");
        }
        Ok(Err(error)) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(request_id, error, "the attachment sweep after a delete failed");
        }
        Err(_elapsed) => {
            tracing::warn!(request_id, "the attachment sweep after a delete took too long");
        }
    }
}

/// The clean-up job's sweep. Never fails: a failure is logged at WARN, and the next run tries
/// again.
pub(crate) async fn sweep_on_schedule(files: &Attachments, pool: &PgPool) {
    match files.sweep(pool, SWEEP_LIMIT).await {
        Ok(report) => {
            let (removed, kept, busy) = (report.removed, report.kept, report.busy);
            tracing::debug!(removed, kept, busy, "the clean-up swept attachment content");
        }
        Err(error) => {
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::warn!(error, "the attachment sweep failed; it runs again after the interval");
        }
    }
}
