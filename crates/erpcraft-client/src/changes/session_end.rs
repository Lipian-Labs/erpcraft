// SPDX-License-Identifier: AGPL-3.0-only
//! How one connection of the feed ends, which failures are worth reconnecting after, a wait
//! that gives way when the feed is closed, and one bounded in time (on the crate's timer:
//! tokio's natively, the browser's in wasm).

use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use futures_channel::oneshot;
use futures_util::future::{Either, select};

use crate::error::ClientError;
use crate::transport::sleep;

/// Statuses from here up to (not including) [`CLIENT_ERRORS_END`] refuse the upgrade for good.
const REDIRECTS_START: u16 = 300;
/// The end of the client statuses.
const CLIENT_ERRORS_END: u16 = 500;
/// `429 Too Many Requests`: worth trying again later.
const TOO_MANY_REQUESTS: u16 = 429;

/// How one connection ended.
#[derive(Debug)]
pub(crate) enum SessionEnd {
    /// The feed was dropped: stop, cleanly.
    Closed,
    /// The feed stopped for good with this error; its subscriptions have ended.
    Fatal(ClientError),
    /// The connection dropped for `cause`: reconnect. `was_ready` when it had been ready, so
    /// the backoff starts again.
    Dropped {
        /// Why.
        cause: ClientError,
        /// Whether the connection had been ready.
        was_ready: bool,
    },
}

/// Whether connecting again cannot help: the server answered the upgrade with a redirect
/// (which the feed does not follow) or a client status other than `429`, such as `404` from a
/// server without the feed.
pub(crate) fn is_permanent(cause: &ClientError) -> bool {
    match cause {
        ClientError::Http { status, .. } => {
            (REDIRECTS_START..CLIENT_ERRORS_END).contains(status) && *status != TOO_MANY_REQUESTS
        }
        _ => false,
    }
}

/// `work`'s output, or `None` as soon as `closed` says the feed was dropped. The feed being
/// dropped is looked at first, so it wins over work that is ready at the same time.
pub(crate) async fn until_closed<T>(
    closed: &mut oneshot::Receiver<()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let work = pin!(work);
    match select(closed, work).await {
        Either::Left(_) => None,
        Either::Right((output, _)) => Some(output),
    }
}

/// `work`'s output, or `None` if it takes longer than `limit`; the work is then dropped.
pub(crate) async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Option<T> {
    let work = pin!(work);
    let timer = pin!(sleep(limit));
    match select(work, timer).await {
        Either::Left((output, _)) => Some(output),
        Either::Right(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll, Waker};

    use super::*;

    fn poll_once<T>(future: impl Future<Output = T>) -> Poll<T> {
        pin!(future).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_write_that_never_ends_gives_way_once_the_feed_is_dropped() {
        let (closer, mut closed) = oneshot::channel::<()>();
        let mut stalled = poll_once(until_closed(&mut closed, std::future::pending::<()>()));
        assert!(stalled.is_pending(), "the feed is still there");
        drop(closer);
        stalled = poll_once(until_closed(&mut closed, std::future::pending::<()>()));
        assert!(matches!(stalled, Poll::Ready(None)));
    }

    #[test]
    fn work_done_while_the_feed_is_there_gives_its_output() {
        let (_closer, mut closed) = oneshot::channel::<()>();
        let done = poll_once(until_closed(&mut closed, std::future::ready(7)));
        assert!(matches!(done, Poll::Ready(Some(7))));
    }

    fn http(status: u16) -> ClientError {
        ClientError::Http { status, request_id: None, idempotency_key: None }
    }

    #[test]
    fn a_refused_upgrade_is_permanent_unless_it_may_pass() {
        for status in [301, 302, 400, 401, 403, 404, 426] {
            assert!(is_permanent(&http(status)), "{status}");
        }
        for status in [429, 500, 502, 503] {
            assert!(!is_permanent(&http(status)), "{status}");
        }
        assert!(!is_permanent(&ClientError::NotSignedIn));
    }
}
