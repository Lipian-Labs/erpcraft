// SPDX-License-Identifier: AGPL-3.0-only
//! What API keys and agent keys (`crate::agent_key`) are both held to: how long a label may be,
//! how a presented key becomes the hash it is looked up by, and when a stored key is refused.
//! Each kind keeps its own table and its own query.

use erpcraft_meta::DEFAULT_DATA_LENGTH;

use crate::clock::Timestamp;
use crate::error::{AuthError, TokenRefusal};
use crate::session::status::{self, TokenState};
use crate::token::{TokenHash, TokenKind};

/// What the database says about a key when it is presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyState {
    /// The key was revoked.
    pub(crate) revoked: bool,
    /// Its user may sign in.
    pub(crate) user_enabled: bool,
}

/// `typed` without the white space at its ends, if a key may be labelled so: not empty, and no
/// longer than the column holds.
pub(crate) fn key_label(typed: &str) -> Option<&str> {
    let label = typed.trim();
    let fits = label.chars().count() <= usize::from(DEFAULT_DATA_LENGTH);
    (!label.is_empty() && fits).then_some(label)
}

/// The hash to look `presented` up by, if it is a well-formed key of `kind`.
///
/// # Errors
/// [`AuthError::TokenRefused`] with [`TokenRefusal::Unknown`] for anything else.
pub(crate) fn presented_hash(kind: TokenKind, presented: &str) -> Result<TokenHash, AuthError> {
    TokenHash::of_presented(kind, presented).ok_or(AuthError::TokenRefused(TokenRefusal::Unknown))
}

/// `Ok` if a key found in state `state` may be used at `now`. A key never expires: it lives until
/// it is revoked.
///
/// # Errors
/// [`AuthError::TokenRefused`] saying why not.
pub(crate) fn ensure_usable(state: KeyState, now: Timestamp) -> Result<(), AuthError> {
    let KeyState { revoked, user_enabled } = state;
    let state = TokenState { expires_at: None, rotated: false, revoked, user_enabled };
    status::check(Some(state), now).map_err(AuthError::TokenRefused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_trimmed_and_holds_from_1_to_140_characters() {
        assert_eq!(key_label("  Brake press 2 "), Some("Brake press 2"));
        let longest = "é".repeat(140);
        assert_eq!(key_label(&longest), Some(longest.as_str()));
        for refused in ["", "   ", "é".repeat(141).as_str()] {
            assert_eq!(key_label(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_key_of_one_kind_is_unknown_as_the_other() {
        let digits = "a".repeat(64);
        for (kind, other) in [("kak_", TokenKind::AgentKey), ("kag_", TokenKind::ApiKey)] {
            let refused = presented_hash(other, &format!("{kind}{digits}"));
            assert!(matches!(refused, Err(AuthError::TokenRefused(TokenRefusal::Unknown))));
        }
    }
}
