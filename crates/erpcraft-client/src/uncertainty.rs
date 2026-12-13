// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a keyed write may have been applied by any try of its call, not only the last. The
//! transport's own retries can follow a try that may have been applied (a `503`, an answer
//! lost after sending) with tries that certainly send nothing (no connection): the call's error
//! must still say its outcome is unknown. [`Mark`] says what one try tells about that, and the
//! call keeps one flag across its tries.

/// The range of successful statuses: the write was applied, by this try or (replayed) by an
/// earlier one. Only these settle an earlier try's uncertainty. No refusal does, though some
/// (`403`, `409`, `412`) come from the server's write transaction after it has looked the key
/// up: the status alone does not prove that this server gave it (an intermediary can refuse
/// with the same status before forwarding), nor that the key was still live (a try sent after
/// the server's replay window is a new attempt, whose refusal says nothing about the first).
const SUCCESS: std::ops::Range<u16> = 200..300;

/// The range of server error statuses, after which a try may or may not have been applied.
const SERVER_ERRORS: std::ops::Range<u16> = 500..600;

/// What one try of a keyed write tells about whether the call's write was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Nothing either way: it certainly sent nothing, or it was refused, which does not say
    /// what an earlier try did.
    Keeps,
    /// It may have been applied: no answer after sending, or a server error.
    Uncertain,
    /// A success: the write was applied, by this try or (replayed) by an earlier one.
    Settles,
}

impl Mark {
    /// What an answer with `status` tells.
    pub(crate) fn of_status(status: u16) -> Self {
        if SERVER_ERRORS.contains(&status) {
            Self::Uncertain
        } else if SUCCESS.contains(&status) {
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
    fn only_a_success_settles_it() {
        for status in [200, 201, 204] {
            assert_eq!(Mark::of_status(status), Mark::Settles, "{status}");
        }
        assert!(!Mark::Settles.update(true));
    }

    #[test]
    fn a_refusal_keeps_it_whatever_its_status() {
        for status in [100, 302, 400, 401, 403, 404, 405, 408, 409, 412, 413, 418, 422, 429] {
            assert_eq!(Mark::of_status(status), Mark::Keeps, "{status}");
        }
        assert_eq!(Mark::of_failure(true), Mark::Keeps);
        assert!(Mark::Keeps.update(true));
        assert!(!Mark::Keeps.update(false));
    }
}
