// SPDX-License-Identifier: AGPL-3.0-only
//! [`race`]: waits for the first of two futures, dropping the other. Written out rather than
//! taken from `tokio::select!`, which needs tokio's macros and expands to code the workspace's
//! lints would have to allow.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

/// Which of two futures finished first, with its output.
pub(super) enum Either<L, R> {
    /// The first.
    Left(L),
    /// The second.
    Right(R),
}

/// The output of whichever of `left` and `right` finishes first; the other is dropped
/// unfinished. When both are ready at the same poll, `left` wins.
pub(super) async fn race<L: Future, R: Future>(left: L, right: R) -> Either<L::Output, R::Output> {
    let mut left = pin!(left);
    let mut right = pin!(right);
    poll_fn(|cx| {
        if let Poll::Ready(output) = left.as_mut().poll(cx) {
            return Poll::Ready(Either::Left(output));
        }
        if let Poll::Ready(output) = right.as_mut().poll(cx) {
            return Poll::Ready(Either::Right(output));
        }
        Poll::Pending
    })
    .await
}
