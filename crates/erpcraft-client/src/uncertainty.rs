// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a keyed write may have been applied by any try of its call, not only the last. The
//! transport's own retries can follow a try that may have been applied (a `503`, an answer
//! lost after sending) with tries that certainly send nothing (no connection): the call's error
//! must still say its outcome is unknown. [`Mark`] says what one try tells about that, and the
//! call keeps one flag across its tries.

/// The refusals the server can only give after it has looked the idempotency key up for this
/// request, in the write's transaction that holds the claim (erpcraft-server's
/// `records/write.rs`, `users/write.rs` and `attachments/write.rs`: claim first, then the
/// change); a write an earlier try applied would have been replayed instead:
///
/// - `403 FORBIDDEN`: a permission refusal, which only the store's check gives (the records'
///   `RecordError::Refused`, erpcraft-files' `FileError::Refused` and the user routes' access
///   check), all inside that transaction; no gate or extractor answers `403`.
/// - `409 CONFLICT`: a unique value taken or a record still linked to (`RecordError::Conflict`
///   from the store's statements), and an email taken (`AuthError::EmailTaken` from creating
///   the user in that transaction).
/// - `412 PRECONDITION_FAILED`: the store's version check (`RecordError::PreconditionFailed`).
///
/// Every other refusal keeps an earlier try's uncertainty, as it can come before the key is
/// looked up: `400` (the body, the key or `If-Match` checked before the transaction), `401`
/// (the record gate's authentication), `404` and `405` (no such route or record type, the
/// extractors), `408` (a proxy), `413` (the router's body limit), `422` (an upload's file or a
/// new password refused before the claim; also a reused key after it, which cannot be told
/// apart), `429` (the rate-limit gate), and any status not placed here (a proxy's, a newer
/// server's).
const AFTER_THE_KEY: [u16; 3] = [403, 409, 412];

/// The range of successful statuses: the write was applied, by this try or (replayed) by an
/// earlier one.
const SUCCESS: std::ops::Range<u16> = 200..300;

/// The range of server error statuses, after which a try may or may not have been applied.
const SERVER_ERRORS: std::ops::Range<u16> = 500..600;

/// What one try of a keyed write tells about whether the call's write was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Nothing either way: it certainly sent nothing, or its answer may have come before the
    /// key lookup.
    Keeps,
    /// It may have been applied: no answer after sending, or a server error.
    Uncertain,
    /// The server answered as it can only after looking the key up (a success, a replay, or a
    /// refusal in [`AFTER_THE_KEY`]): what an earlier try did is settled by this answer.
    Settles,
}

impl Mark {
    /// What an answer with `status` tells.
    pub(crate) fn of_status(status: u16) -> Self {
        if SERVER_ERRORS.contains(&status) {
            Self::Uncertain
        } else if SUCCESS.contains(&status) || AFTER_THE_KEY.contains(&status) {
            Self::Settles
        } else {
            Self::Keeps
        }
    }

    /// What a failure tells: nothing when it `certainly_unsent` anything, else uncertain.
    pub(crate) fn of_failure(certainly_unsent: bool) -> Self {
        if certainly_unsent { Self::Keeps } else { Self::Uncertain }
    }

    /// The call's flag after this try, given the flag before it.
    pub(crate) fn update(self, uncertain: bool) -> bool {
        match self {
            Self::Keeps => uncertain,
            Self::Uncertain => true,
            Self::Settles => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_error_or_a_lost_answer_makes_the_call_uncertain() {
        for status in [500, 502, 503, 504] {
            assert_eq!(Mark::of_status(status), Mark::Uncertain, "{status}");
        }
        assert_eq!(Mark::of_failure(false), Mark::Uncertain);
        assert!(Mark::Uncertain.update(false));
    }

    #[test]
    fn only_an_answer_given_after_the_key_lookup_settles_it() {
        for status in [200, 201, 204, 403, 409, 412] {
            assert_eq!(Mark::of_status(status), Mark::Settles, "{status}");
        }
        assert!(!Mark::Settles.update(true));
    }

    #[test]
    fn an_answer_that_can_come_before_the_key_lookup_keeps_it() {
        for status in [100, 302, 400, 401, 404, 405, 408, 413, 418, 422, 429] {
            assert_eq!(Mark::of_status(status), Mark::Keeps, "{status}");
        }
        assert_eq!(Mark::of_failure(true), Mark::Keeps);
        assert!(Mark::Keeps.update(true));
        assert!(!Mark::Keeps.update(false));
    }
}
