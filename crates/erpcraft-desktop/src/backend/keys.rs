// SPDX-License-Identifier: AGPL-3.0-only
//! The idempotency keys of the writes on their way. Each write (create, update, replace,
//! delete) is sent with a key made here before it is sent, kept under the number of its first
//! attempt, so the key is held even when the error carries none. A retry (`retry_of` naming
//! the first attempt) is sent with that same key: a server that applied the first attempt
//! answers with its stored result instead of applying it twice. A key is forgotten once its
//! write is answered with anything but [`Failure::OutcomeUnknown`], and at most [`MAX_KEPT`]
//! are kept, the oldest dropped first.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use erpcraft_client::IdempotencyKey;
use erpcraft_ui::Outcome;
use erpcraft_ui_model::{Failure, RequestId};

/// The most keys kept at once. A screen has one request out at a time and the model remembers
/// at most 16 writes whose form was left before their answer; twice that leaves room for both.
/// A retry whose key was dropped is not sent (see [`WriteKeys::key_for`]).
const MAX_KEPT: usize = 32;

/// The key a write is sent with, and the first attempt it is kept under.
pub(super) struct WriteKey {
    /// The number of the write's first attempt.
    pub(super) first: RequestId,
    /// The key every attempt of the write is sent with.
    pub(super) key: IdempotencyKey,
}

/// The keys of the writes not yet answered for certain, by first attempt, oldest first.
#[derive(Default)]
pub(super) struct WriteKeys {
    kept: Mutex<VecDeque<(RequestId, IdempotencyKey)>>,
}

impl WriteKeys {
    /// The key for write `id`: a new one kept under `id` for a first attempt, or for a retry
    /// (`retry_of`) the key of the first attempt it repeats.
    ///
    /// # Errors
    /// [`Failure::Unreachable`], and nothing is to be sent: for a retry whose key is no longer
    /// kept (sending it under another key could apply it twice; the form keeps offering Reload
    /// and Discard), or when the system gives no random bytes for a new key.
    pub(super) fn key_for(
        &self,
        id: RequestId,
        retry_of: Option<RequestId>,
    ) -> Result<WriteKey, Failure> {
        if let Some(first) = retry_of {
            let key = self.with(|kept| key_of(kept, first)).ok_or(Failure::Unreachable)?;
            return Ok(WriteKey { first, key });
        }
        // The cause (no randomness) is not one the screens can show; nothing was sent.
        let key = IdempotencyKey::random().map_err(|_no_random_bytes| Failure::Unreachable)?;
        self.with(|kept| {
            if kept.len() >= MAX_KEPT {
                kept.pop_front();
            }
            kept.push_back((id, key.clone()));
        });
        Ok(WriteKey { first: id, key })
    }

    /// Takes the outcome of an attempt of the write first sent as `first`: its key is kept
    /// while the outcome is not known, and forgotten on any other outcome.
    pub(super) fn settle(&self, first: RequestId, outcome: &Outcome) {
        if !matches!(outcome, Err(Failure::OutcomeUnknown)) {
            self.with(|kept| kept.retain(|(id, _)| *id != first));
        }
    }

    fn with<R>(&self, work: impl FnOnce(&mut VecDeque<(RequestId, IdempotencyKey)>) -> R) -> R {
        // Nothing here panics while holding the lock; were it poisoned, the queue is still whole.
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut kept)
    }
}

/// The key kept under `first`.
fn key_of(
    kept: &VecDeque<(RequestId, IdempotencyKey)>,
    first: RequestId,
) -> Option<IdempotencyKey> {
    kept.iter().find(|(id, _)| *id == first).map(|(_, key)| key.clone())
}

#[cfg(test)]
mod tests {
    use erpcraft_ui_model::Answer;

    use super::*;

    fn first_key(keys: &WriteKeys, id: u64) -> IdempotencyKey {
        keys.key_for(RequestId(id), None).unwrap().key
    }

    #[test]
    fn each_write_gets_its_own_key_and_a_retry_the_first_attempts() {
        let keys = WriteKeys::default();
        let first = first_key(&keys, 1);
        let other = first_key(&keys, 2);
        assert_ne!(first, other);
        let retry = keys.key_for(RequestId(3), Some(RequestId(1))).unwrap();
        assert_eq!(retry.first, RequestId(1));
        assert_eq!(retry.key, first);
    }

    #[test]
    fn a_key_is_kept_while_the_outcome_is_not_known() {
        let keys = WriteKeys::default();
        let first = first_key(&keys, 1);
        keys.settle(RequestId(1), &Err(Failure::OutcomeUnknown));
        assert_eq!(keys.key_for(RequestId(2), Some(RequestId(1))).unwrap().key, first);
    }

    #[test]
    fn a_key_is_forgotten_once_its_write_is_answered() {
        for outcome in [
            Ok(Answer::Done),
            Err(Failure::Unreachable),
            Err(Failure::SignedOut),
            Err(Failure::Refused(erpcraft_api::ApiError::new(
                erpcraft_api::ErrorCode::PreconditionFailed,
                "Changed.",
            ))),
        ] {
            let keys = WriteKeys::default();
            let _first = first_key(&keys, 1);
            keys.settle(RequestId(1), &outcome);
            let retry = keys.key_for(RequestId(2), Some(RequestId(1)));
            assert!(matches!(retry, Err(Failure::Unreachable)), "{outcome:?}");
        }
    }

    #[test]
    fn a_retry_of_a_write_never_kept_is_not_sent() {
        let keys = WriteKeys::default();
        assert!(matches!(
            keys.key_for(RequestId(2), Some(RequestId(1))),
            Err(Failure::Unreachable)
        ));
    }

    #[test]
    fn only_the_newest_keys_are_kept() {
        let keys = WriteKeys::default();
        for id in 1..=33 {
            let _key = first_key(&keys, id);
        }
        // 33 writes, 32 kept: the first is dropped, the second still held.
        assert!(matches!(
            keys.key_for(RequestId(40), Some(RequestId(1))),
            Err(Failure::Unreachable)
        ));
        assert!(keys.key_for(RequestId(41), Some(RequestId(2))).is_ok());
    }
}
