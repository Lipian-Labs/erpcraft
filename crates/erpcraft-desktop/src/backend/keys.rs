// SPDX-License-Identifier: AGPL-3.0-only
//! The idempotency keys of the writes on their way. Each write (create, update, replace,
//! delete) is sent with a key made here before it is sent, kept under the number of its first
//! attempt with the moment it was made, so the key is held even when the error carries none. A
//! retry (`retry_of` naming the first attempt) is sent with that same key: a server that
//! applied the first attempt answers with its stored result instead of applying it twice.
//!
//! The server keeps a key's stored answer for its key lifetime, never less than an hour
//! (erpcraft-server's `MIN_IDEMPOTENCY_LIFETIME`), and takes the key as new after that, so a
//! later retry of a committed create would create it again. A retry is therefore sent only
//! while its key is younger than [`REPLAY_WINDOW`]; past it, or when the key is gone (dropped
//! as one of more than [`MAX_KEPT`], or never kept), the retry is not sent and the model is
//! answered [`Failure::CannotRetry`].
//!
//! A key is forgotten once its write is settled: a first attempt by anything but
//! [`Failure::OutcomeUnknown`]; a retry by a success, a refusal other than a rate limit, or
//! [`Failure::SignedOut`]. A retry that was unreachable, not known or rate limited settles
//! nothing (the model offers Retry again), so the first attempt's key stays.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use erpcraft_api::ErrorCode;
use erpcraft_client::{ClientError, IdempotencyKey};
use erpcraft_ui::Outcome;
use erpcraft_ui_model::{Failure, RequestId};

/// The most keys kept at once. A screen has one request out at a time and the model remembers
/// at most 16 writes whose form was left before their answer; twice that leaves room for both.
/// A retry whose key was dropped is not sent (see [`WriteKeys::key_for`]).
const MAX_KEPT: usize = 32;

/// How old a key may be when its retry starts. The retry must reach the server before the
/// server's stored answer for the key expires, at least an hour after the first attempt
/// reached it (later than the key was made). A retry may take three calls: a send refused
/// for an expired token, the refresh, and the send again. Each call starts tries for up to
/// `erpcraft_client::DEFAULT_MAX_ELAPSED` (ten minutes), the last of them taking up to its
/// 30-second timeout and a few seconds for a held body, so the second send's last try starts
/// at most about 31 minutes after the retry did. 25 minutes plus that stays under the hour
/// with minutes to spare.
pub(super) const REPLAY_WINDOW: Duration = Duration::from_secs(25 * 60);

/// Where the time a key was made, and the time a retry starts, come from.
pub(super) trait Clock: Send + Sync {
    /// The time now.
    fn now(&self) -> Instant;
}

/// The system's monotonic clock.
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Why a write was not sent.
#[derive(Debug, thiserror::Error)]
pub(super) enum PrepareError {
    /// A retry's first attempt has no key kept (dropped as one of too many, or never kept).
    #[error("the first attempt's idempotency key is no longer kept")]
    KeyGone,
    /// A retry's key is so old that the server may no longer hold its stored answer.
    #[error("the first attempt's idempotency key is {age:?} old, past the replay window")]
    KeyTooOld {
        /// How old the key is.
        age: Duration,
    },
    /// No key could be made for a first attempt.
    #[error("no idempotency key could be made")]
    NoKey(#[source] ClientError),
}

impl PrepareError {
    /// What the model is told: the retry cannot be made, or (no key for a first attempt)
    /// nothing was sent.
    pub(super) fn failure(&self) -> Failure {
        match self {
            Self::KeyGone | Self::KeyTooOld { .. } => Failure::CannotRetry,
            Self::NoKey(_) => Failure::Unreachable,
        }
    }
}

/// Which attempt of which write a request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WriteAttempt {
    /// The number of the write's first attempt, which its key is kept under.
    pub(super) first: RequestId,
    /// Whether this attempt is a retry of the first.
    pub(super) retry: bool,
}

/// The key a write is sent with, and which attempt it is.
pub(super) struct WriteKey {
    /// The attempt.
    pub(super) attempt: WriteAttempt,
    /// The key every attempt of the write is sent with.
    pub(super) key: IdempotencyKey,
}

/// A kept key: its write's first attempt, the key, and when it was made.
struct Kept {
    first: RequestId,
    key: IdempotencyKey,
    made: Instant,
}

/// The keys of the writes not yet settled, by first attempt, oldest first.
pub(super) struct WriteKeys {
    kept: Mutex<VecDeque<Kept>>,
    clock: Arc<dyn Clock>,
}

impl Default for WriteKeys {
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemClock))
    }
}

impl WriteKeys {
    /// Keys whose times come from `clock`.
    pub(super) fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self { kept: Mutex::default(), clock }
    }

    /// The key for write `id`: a new one kept under `id` for a first attempt, or for a retry
    /// (`retry_of`) the key of the first attempt it repeats.
    ///
    /// # Errors
    /// Nothing is to be sent: [`PrepareError::KeyGone`] or [`PrepareError::KeyTooOld`] for a
    /// retry (sending it under another key, or after the server forgot the key, could apply it
    /// twice), [`PrepareError::NoKey`] when the system gives no random bytes for a new key.
    pub(super) fn key_for(
        &self,
        id: RequestId,
        retry_of: Option<RequestId>,
    ) -> Result<WriteKey, PrepareError> {
        if let Some(first) = retry_of {
            let key = self.kept_key(first)?;
            return Ok(WriteKey { attempt: WriteAttempt { first, retry: true }, key });
        }
        let key = IdempotencyKey::random().map_err(PrepareError::NoKey)?;
        let made = self.clock.now();
        self.with(|kept| {
            if kept.len() >= MAX_KEPT {
                kept.pop_front();
            }
            kept.push_back(Kept { first: id, key: key.clone(), made });
        });
        Ok(WriteKey { attempt: WriteAttempt { first: id, retry: false }, key })
    }

    /// Takes the outcome of `attempt`: its write's key is forgotten if the outcome settles the
    /// write, and kept otherwise.
    pub(super) fn settle(&self, attempt: WriteAttempt, outcome: &Outcome) {
        let settled = if attempt.retry { settles_retry(outcome) } else { settles_first(outcome) };
        if settled {
            self.with(|kept| kept.retain(|entry| entry.first != attempt.first));
        }
    }

    /// The key kept under `first`, while it is young enough to be sent again; a key too old is
    /// dropped.
    fn kept_key(&self, first: RequestId) -> Result<IdempotencyKey, PrepareError> {
        let now = self.clock.now();
        self.with(|kept| {
            let entry =
                kept.iter().find(|entry| entry.first == first).ok_or(PrepareError::KeyGone)?;
            let age = now.saturating_duration_since(entry.made);
            if age < REPLAY_WINDOW {
                return Ok(entry.key.clone());
            }
            kept.retain(|entry| entry.first != first);
            Err(PrepareError::KeyTooOld { age })
        })
    }

    fn with<R>(&self, work: impl FnOnce(&mut VecDeque<Kept>) -> R) -> R {
        // Nothing here panics while holding the lock; were it poisoned, the queue is still whole.
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut kept)
    }
}

/// Whether the outcome of a first attempt settles its write: anything but an outcome not known.
fn settles_first(outcome: &Outcome) -> bool {
    !matches!(outcome, Err(Failure::OutcomeUnknown))
}

/// Whether the outcome of a retry settles its write. An unreachable server, an outcome not
/// known and a rate limit leave the write as it was (the model offers Retry again);
/// [`Failure::CannotRetry`] is never the outcome of a retry that was sent.
fn settles_retry(outcome: &Outcome) -> bool {
    match outcome {
        Ok(_) | Err(Failure::SignedOut) => true,
        Err(Failure::Refused(error)) => error.code != ErrorCode::RateLimited,
        Err(Failure::Unreachable | Failure::OutcomeUnknown | Failure::CannotRetry) => false,
    }
}

/// A clock the tests move by hand.
#[cfg(test)]
pub(super) struct FakeClock {
    start: Instant,
    elapsed: Mutex<Duration>,
}

#[cfg(test)]
impl FakeClock {
    /// A clock standing still.
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self { start: Instant::now(), elapsed: Mutex::default() })
    }

    /// Moves the clock on by `by`.
    pub(super) fn advance(&self, by: Duration) {
        let mut elapsed = self.elapsed.lock().unwrap_or_else(PoisonError::into_inner);
        *elapsed = elapsed.saturating_add(by);
    }
}

#[cfg(test)]
impl Clock for FakeClock {
    fn now(&self) -> Instant {
        let elapsed = *self.elapsed.lock().unwrap_or_else(PoisonError::into_inner);
        self.start.checked_add(elapsed).unwrap_or(self.start)
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ApiError;
    use erpcraft_ui_model::Answer;

    use super::*;

    const FIRST: WriteAttempt = WriteAttempt { first: RequestId(1), retry: false };
    const RETRY: WriteAttempt = WriteAttempt { first: RequestId(1), retry: true };

    fn refused(code: ErrorCode) -> Outcome {
        Err(Failure::Refused(ApiError::new(code, "Refused.")))
    }

    fn first_key(keys: &WriteKeys, id: u64) -> IdempotencyKey {
        keys.key_for(RequestId(id), None).unwrap().key
    }

    fn retry_key(keys: &WriteKeys, id: u64, first: u64) -> Result<WriteKey, PrepareError> {
        keys.key_for(RequestId(id), Some(RequestId(first)))
    }

    #[test]
    fn each_write_gets_its_own_key_and_a_retry_the_first_attempts() {
        let keys = WriteKeys::default();
        let first = first_key(&keys, 1);
        let other = first_key(&keys, 2);
        assert_ne!(first, other);
        let retry = retry_key(&keys, 3, 1).unwrap();
        assert_eq!(retry.attempt, RETRY);
        assert_eq!(retry.key, first);
    }

    #[test]
    fn a_first_attempt_keeps_its_key_only_while_the_outcome_is_not_known() {
        let keys = WriteKeys::default();
        let first = first_key(&keys, 1);
        keys.settle(FIRST, &Err(Failure::OutcomeUnknown));
        assert_eq!(retry_key(&keys, 2, 1).unwrap().key, first);
        for outcome in [
            Ok(Answer::Done),
            Err(Failure::Unreachable),
            Err(Failure::SignedOut),
            refused(ErrorCode::PreconditionFailed),
            refused(ErrorCode::RateLimited),
        ] {
            let keys = WriteKeys::default();
            let _first = first_key(&keys, 1);
            keys.settle(FIRST, &outcome);
            assert!(matches!(retry_key(&keys, 2, 1), Err(PrepareError::KeyGone)), "{outcome:?}");
        }
    }

    #[test]
    fn a_retry_that_settles_nothing_keeps_the_first_attempts_key() {
        for outcome in [
            Err(Failure::Unreachable),
            Err(Failure::OutcomeUnknown),
            refused(ErrorCode::RateLimited),
        ] {
            let keys = WriteKeys::default();
            let first = first_key(&keys, 1);
            keys.settle(FIRST, &Err(Failure::OutcomeUnknown));
            keys.settle(RETRY, &outcome);
            assert_eq!(retry_key(&keys, 3, 1).unwrap().key, first, "{outcome:?}");
        }
    }

    #[test]
    fn a_retry_that_settles_the_write_forgets_its_key() {
        for outcome in [
            Ok(Answer::Done),
            Err(Failure::SignedOut),
            refused(ErrorCode::PreconditionFailed),
            refused(ErrorCode::ValidationFailed),
        ] {
            let keys = WriteKeys::default();
            let _first = first_key(&keys, 1);
            keys.settle(FIRST, &Err(Failure::OutcomeUnknown));
            keys.settle(RETRY, &outcome);
            assert!(matches!(retry_key(&keys, 3, 1), Err(PrepareError::KeyGone)), "{outcome:?}");
        }
    }

    #[test]
    fn a_retry_inside_the_replay_window_is_sent_with_the_key() {
        let clock = FakeClock::new();
        let keys = WriteKeys::with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let first = first_key(&keys, 1);
        clock.advance(Duration::from_secs(24 * 60 + 59));
        assert_eq!(retry_key(&keys, 2, 1).unwrap().key, first);
    }

    #[test]
    fn a_retry_past_the_replay_window_cannot_be_made() {
        let clock = FakeClock::new();
        let keys = WriteKeys::with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let _first = first_key(&keys, 1);
        clock.advance(Duration::from_secs(25 * 60));
        let too_old = retry_key(&keys, 2, 1);
        assert!(matches!(too_old, Err(PrepareError::KeyTooOld { age }) if age.as_secs() == 1500));
        assert_eq!(PrepareError::KeyTooOld { age: Duration::ZERO }.failure(), Failure::CannotRetry);
        // The key is dropped: a later retry finds none.
        assert!(matches!(retry_key(&keys, 3, 1), Err(PrepareError::KeyGone)));
    }

    #[test]
    fn a_retry_of_a_write_never_kept_cannot_be_made() {
        let keys = WriteKeys::default();
        assert!(matches!(retry_key(&keys, 2, 1), Err(PrepareError::KeyGone)));
        assert_eq!(PrepareError::KeyGone.failure(), Failure::CannotRetry);
    }

    #[test]
    fn only_the_newest_keys_are_kept() {
        let keys = WriteKeys::default();
        for id in 1..=33 {
            let _key = first_key(&keys, id);
        }
        // 33 writes, 32 kept: the first is dropped, the second still held.
        assert!(matches!(retry_key(&keys, 40, 1), Err(PrepareError::KeyGone)));
        assert!(retry_key(&keys, 41, 2).is_ok());
    }

    #[test]
    fn no_key_for_a_first_attempt_is_unreachable() {
        assert_eq!(PrepareError::NoKey(ClientError::NotSignedIn).failure(), Failure::Unreachable);
    }
}
