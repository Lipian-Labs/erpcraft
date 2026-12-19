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
//! while its key is younger than [`REPLAY_WINDOW`] by both the monotonic clock and the wall
//! clock: the monotonic one does not count time the machine was suspended (on Linux), while
//! the server's stored answer goes on ageing; the wall clock can be set back, and a key it says
//! was made in the future has an age no one knows, so it counts as too old. Past the window,
//! or when the key is gone (dropped
//! as one of more than [`MAX_KEPT`], or never kept), the retry is not sent and the model is
//! answered [`Failure::CannotRetry`].
//!
//! A key is forgotten once its write is settled: a first attempt by anything but
//! [`Failure::OutcomeUnknown`]; a retry by a success, a refusal other than a rate limit, or
//! [`Failure::SignedOut`]. A retry that was unreachable, not known, rate limited or refused
//! before sending ([`Failure::NotSent`]) settles nothing (the model offers Retry again), so the
//! first attempt's key stays. A first attempt refused before sending settles: nothing was sent.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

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
    /// The monotonic time now (it may stand still while the machine is suspended).
    fn now(&self) -> Instant;
    /// The wall-clock time now (it goes on during a suspension, and may be set back).
    fn wall(&self) -> SystemTime;
}

/// The system's clocks.
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// A moment on both clocks.
#[derive(Debug, Clone, Copy)]
struct Moment {
    monotonic: Instant,
    wall: SystemTime,
}

impl Moment {
    /// Now, on `clock`.
    fn of(clock: &dyn Clock) -> Self {
        Self { monotonic: clock.now(), wall: clock.wall() }
    }
}

/// How long ago `made` was, at `now`: the longer of the two clocks' measures, or `None` when
/// the wall clock says `made` is still to come (it was set back), so the age is not known.
fn key_age(made: Moment, now: Moment) -> Option<Duration> {
    let monotonic = now.monotonic.saturating_duration_since(made.monotonic);
    let wall = now.wall.duration_since(made.wall).ok()?;
    Some(monotonic.max(wall))
}

/// Why a write was not sent.
#[derive(Debug, thiserror::Error)]
pub(super) enum PrepareError {
    /// A retry's first attempt has no key kept (dropped as one of too many, or never kept).
    #[error("the first attempt's idempotency key is no longer kept")]
    KeyGone,
    /// A retry's key is so old that the server may no longer hold its stored answer, or its age
    /// is not known (the wall clock was set back since it was made).
    #[error("the first attempt's idempotency key is past the replay window (age {age:?})")]
    KeyTooOld {
        /// How old the key is, by the clock that says it is older; `None` when not known.
        age: Option<Duration>,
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
    made: Moment,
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
        let made = Moment::of(self.clock.as_ref());
        self.with(|kept| {
            if kept.len() >= MAX_KEPT {
                kept.pop_front();
            }
            kept.push_back(Kept { first: id, key: key.clone(), made });
        });
        Ok(WriteKey { attempt: WriteAttempt { first: id, retry: false }, key })
    }

    /// Whether `attempt`'s key may still be sent, checked right before each send the backend
    /// makes, so a suspension between preparing a write and sending it cannot carry the key
    /// past the window. A key too old is dropped.
    ///
    /// # Errors
    /// When the key is past the replay window or gone, nothing is to be sent:
    /// [`Failure::CannotRetry`] for a retry; [`Failure::Unreachable`] for a first attempt, which
    /// has applied nothing yet (it was not sent, or its only send was refused for the token).
    pub(super) fn check(&self, attempt: WriteAttempt) -> Result<(), Failure> {
        match self.kept_key(attempt.first) {
            Ok(_key) => Ok(()),
            Err(_too_old_or_gone) if attempt.retry => Err(Failure::CannotRetry),
            Err(_too_old_or_gone) => Err(Failure::Unreachable),
        }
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
        let now = Moment::of(self.clock.as_ref());
        self.with(|kept| {
            let entry =
                kept.iter().find(|entry| entry.first == first).ok_or(PrepareError::KeyGone)?;
            let age = key_age(entry.made, now);
            if age.is_some_and(|age| age < REPLAY_WINDOW) {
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
/// known, a rate limit, a refusal with a code this build does not know and a retry the client
/// refused before sending leave the write as it was (the model offers Retry again, so the key
/// must still be there); [`Failure::CannotRetry`] is never the outcome of a retry that was sent.
fn settles_retry(outcome: &Outcome) -> bool {
    match outcome {
        // A provider's failures answer only a sign-in, never a write: listed to be complete.
        Ok(_) | Err(Failure::SignedOut | Failure::Provider(_) | Failure::BrowserNotOpened) => true,
        Err(Failure::Refused(error)) => error.code != ErrorCode::RateLimited,
        // A refusal this build cannot read says nothing it can trust about the first attempt:
        // the key is kept, as the model keeps Retry (`form::leaves_unknown`). So does a retry
        // that was never sent: the first attempt may still have been applied.
        Err(
            Failure::Unreachable
            | Failure::OutcomeUnknown
            | Failure::CannotRetry
            | Failure::RefusedUnknown(_)
            | Failure::NotSent(_),
        ) => false,
    }
}

/// Clocks the tests move by hand, each on its own.
#[cfg(test)]
pub(super) struct FakeClock {
    start: Instant,
    elapsed: Mutex<Duration>,
    wall: Mutex<SystemTime>,
}

#[cfg(test)]
impl FakeClock {
    /// Clocks standing still.
    pub(super) fn new() -> Arc<Self> {
        let wall = Mutex::new(SystemTime::now());
        Arc::new(Self { start: Instant::now(), elapsed: Mutex::default(), wall })
    }

    /// Moves both clocks on by `by`.
    pub(super) fn advance(&self, by: Duration) {
        self.advance_monotonic(by);
        self.advance_wall(by);
    }

    /// Moves the monotonic clock on by `by`.
    pub(super) fn advance_monotonic(&self, by: Duration) {
        let mut elapsed = self.elapsed.lock().unwrap_or_else(PoisonError::into_inner);
        *elapsed = elapsed.saturating_add(by);
    }

    /// Moves the wall clock on by `by`, as during a suspension.
    pub(super) fn advance_wall(&self, by: Duration) {
        let mut wall = self.wall.lock().unwrap_or_else(PoisonError::into_inner);
        *wall = wall.checked_add(by).unwrap_or(*wall);
    }

    /// Sets the wall clock back by `by`.
    pub(super) fn set_wall_back(&self, by: Duration) {
        let mut wall = self.wall.lock().unwrap_or_else(PoisonError::into_inner);
        *wall = wall.checked_sub(by).unwrap_or(*wall);
    }
}

#[cfg(test)]
impl Clock for FakeClock {
    fn now(&self) -> Instant {
        let elapsed = *self.elapsed.lock().unwrap_or_else(PoisonError::into_inner);
        self.start.checked_add(elapsed).unwrap_or(self.start)
    }

    fn wall(&self) -> SystemTime {
        *self.wall.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Refused by the client before sending, as for a link with no single id.
    fn not_sent() -> Outcome {
        Err(Failure::NotSent(ApiError::new(ErrorCode::PreconditionFailed, "Not sent.")))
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
            not_sent(),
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
            Err(Failure::RefusedUnknown("A newer server refused this.".to_owned())),
            not_sent(),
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

    /// Keys on fake clocks, with write 1's key made.
    fn keys_on_fake_clocks() -> (Arc<FakeClock>, WriteKeys, IdempotencyKey) {
        let clock = FakeClock::new();
        let keys = WriteKeys::with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let first = first_key(&keys, 1);
        (clock, keys, first)
    }

    /// Whether `prepared` is refused as too old, with `age`.
    fn too_old(prepared: &Result<WriteKey, PrepareError>, expected: Option<Duration>) -> bool {
        matches!(prepared, Err(PrepareError::KeyTooOld { age }) if *age == expected)
    }

    #[test]
    fn a_retry_inside_the_replay_window_on_both_clocks_is_sent_with_the_key() {
        let (clock, keys, first) = keys_on_fake_clocks();
        clock.advance(Duration::from_secs(24 * 60 + 59));
        assert_eq!(retry_key(&keys, 2, 1).unwrap().key, first);
    }

    #[test]
    fn a_retry_past_the_replay_window_cannot_be_made() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance(Duration::from_secs(25 * 60));
        assert!(too_old(&retry_key(&keys, 2, 1), Some(Duration::from_secs(1500))));
        assert_eq!(PrepareError::KeyTooOld { age: None }.failure(), Failure::CannotRetry);
        // The key is dropped: a later retry finds none.
        assert!(matches!(retry_key(&keys, 3, 1), Err(PrepareError::KeyGone)));
    }

    #[test]
    fn a_suspension_the_monotonic_clock_missed_is_counted_by_the_wall_clock() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance_wall(Duration::from_secs(25 * 60));
        assert!(too_old(&retry_key(&keys, 2, 1), Some(Duration::from_secs(1500))));
    }

    #[test]
    fn a_wall_clock_that_stood_still_does_not_hide_the_monotonic_age() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance_monotonic(Duration::from_secs(25 * 60));
        assert!(too_old(&retry_key(&keys, 2, 1), Some(Duration::from_secs(1500))));
    }

    #[test]
    fn a_wall_clock_set_back_leaves_the_age_unknown_and_too_old() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.set_wall_back(Duration::from_secs(1));
        assert!(too_old(&retry_key(&keys, 2, 1), None));
    }

    #[test]
    fn a_key_still_inside_the_window_may_be_sent() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance(Duration::from_secs(24 * 60 + 59));
        assert_eq!(keys.check(FIRST), Ok(()));
        assert_eq!(keys.check(RETRY), Ok(()));
    }

    #[test]
    fn a_key_that_passed_the_window_before_a_send_is_not_sent() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance(Duration::from_secs(25 * 60));
        assert_eq!(keys.check(RETRY), Err(Failure::CannotRetry));
        // The key is dropped by the first check: a first attempt finds none either.
        assert_eq!(keys.check(FIRST), Err(Failure::Unreachable));
    }

    #[test]
    fn a_first_attempts_key_too_old_before_its_send_is_unreachable() {
        let (clock, keys, _first) = keys_on_fake_clocks();
        clock.advance_wall(Duration::from_secs(25 * 60));
        assert_eq!(keys.check(FIRST), Err(Failure::Unreachable));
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
