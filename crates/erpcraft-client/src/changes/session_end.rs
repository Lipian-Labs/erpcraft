// SPDX-License-Identifier: AGPL-3.0-only
//! How one connection of the feed ends, which failures are worth reconnecting after, and a
//! wait that gives way when the feed is closed.

use std::future::Future;
use std::pin::pin;

use futures_channel::oneshot;
use futures_util::future::{Either, select};

use crate::error::ClientError;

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

/// `work`'s output, or `None` as soon as `closed` says the feed was dropped.
pub(crate) async fn until_closed<T>(
    closed: &mut oneshot::Receiver<()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let work = pin!(work);
    match select(work, closed).await {
        Either::Left((output, _)) => Some(output),
        Either::Right(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
