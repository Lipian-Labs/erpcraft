// SPDX-License-Identifier: AGPL-3.0-only
//! [`Backend`]: who makes the requests the screens ask for. The views never talk to the server
//! themselves: the program that opens them supplies a backend (the desktop's runs
//! `erpcraft-client` on its own tokio runtime; a browser's would use `fetch`; a test's answers
//! from a script), so this crate names no runtime, no network and no platform.

use std::future::Future;
use std::pin::Pin;

use erpcraft_ui_model::{Answer, Effect, Failure};

/// What a request gave: the answer, or why there is none.
pub type Outcome = Result<Answer, Failure>;

/// A request on its way. It is polled on GPUI's foreground executor, the thread that draws, so
/// it need not be `Send` (a browser's futures are not): it must not block, only wait.
pub type PendingOutcome = Pin<Box<dyn Future<Output = Outcome>>>;

/// Makes the requests the screens ask for.
pub trait Backend: 'static {
    /// Starts `effect`'s request and gives its outcome when it is done. The work itself may run
    /// anywhere (a runtime of the backend's own, the browser's event loop); the future only
    /// waits for it.
    ///
    /// The whole effect comes, not only its request: a write is sent with an idempotency key
    /// the backend keeps under the effect's `id`, and an effect whose `retry_of` names a first
    /// attempt is that same write again, to be sent with the first attempt's key, so a server
    /// that applied it answers with the stored result instead of applying it twice.
    fn run(&self, effect: Effect) -> PendingOutcome;
}
