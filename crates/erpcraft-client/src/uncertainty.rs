// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a keyed write may have been applied by any try of its call, not only the last. The
//! transport's own retries can follow a try that may have been applied (a `503`, an answer
//! lost after sending) with tries that certainly send nothing (no connection): the call's error
//! must still say its outcome is unknown. [`Mark`] says what one try tells about that, and the
//! call keeps one flag across its tries.

/// The statuses after which a try was not applied but which say nothing about an earlier try:
/// they can come before the server looks the idempotency key up (authentication, a proxy's
/// timeout, the rate limit's gate), so a write an earlier try applied is not replayed by them.
const BEFORE_THE_KEY: [u16; 3] = [401, 408, 429];

/// The range of server error statuses, after which a try may or may not have been applied.
const SERVER_ERRORS: std::ops::Range<u16> = 500..600;

/// What one try of a keyed write tells about whether the call's write was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Nothing either way: it certainly sent nothing, or was answered before the key lookup.
    Keeps,
    /// It may have been applied: no answer after sending, or a server error.
    Uncertain,
    /// The server answered after looking the key up (a success, a replay, or a refusal): what
    /// an earlier try did is settled by this answer.
    Settles,
}

impl Mark {
    /// What an answer with `status` tells.
    pub(crate) fn of_status(status: u16) -> Self {
        if SERVER_ERRORS.contains(&status) {
            Self::Uncertain
        } else if BEFORE_THE_KEY.contains(&status) {
            Self::Keeps
        } else {
            Self::Settles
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
    fn only_an_answer_after_the_key_lookup_settles_it() {
        for status in [200, 201, 204, 400, 403, 404, 409, 412, 422] {
            assert_eq!(Mark::of_status(status), Mark::Settles, "{status}");
        }
        assert!(!Mark::Settles.update(true));
        for status in [401, 408, 429] {
            assert_eq!(Mark::of_status(status), Mark::Keeps, "{status}");
        }
        assert_eq!(Mark::of_failure(true), Mark::Keeps);
        assert!(Mark::Keeps.update(true));
        assert!(!Mark::Keeps.update(false));
    }
}
