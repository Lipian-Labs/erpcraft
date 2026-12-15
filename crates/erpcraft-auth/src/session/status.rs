// SPDX-License-Identifier: AGPL-3.0-only
//! Whether a stored token may be used at a given time: a pure function of what the database
//! says about it, so every refusal is tested without a database or a real clock.

use crate::clock::Timestamp;
use crate::error::TokenRefusal;

/// What the database says about a token, its session and its user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TokenState {
    /// When it stops being accepted; `None` for an API key or an agent key, which lives until
    /// revoked.
    pub(crate) expires_at: Option<Timestamp>,
    /// A refresh token already exchanged for a new pair.
    pub(crate) rotated: bool,
    /// Its session was signed out or ended, or the API key or agent key was revoked.
    pub(crate) revoked: bool,
    /// Its user may sign in.
    pub(crate) user_enabled: bool,
}

/// `Ok` if the token found (`None`: no such token in the tenant) may be used at `now`.
///
/// The order matters: a revoked session stays revoked whatever else is true; a reused refresh
/// token is reported as reuse even after it expired, so the caller revokes its session.
///
/// # Errors
/// Why the token is refused.
pub(crate) fn check(state: Option<TokenState>, now: Timestamp) -> Result<(), TokenRefusal> {
    let Some(state) = state else {
        return Err(TokenRefusal::Unknown);
    };
    if state.revoked {
        return Err(TokenRefusal::Revoked);
    }
    if state.rotated {
        return Err(TokenRefusal::Reused);
    }
    if state.expires_at.is_some_and(|expires_at| now >= expires_at) {
        return Err(TokenRefusal::Expired);
    }
    if !state.user_enabled {
        return Err(TokenRefusal::UserDisabled);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUED: Timestamp = Timestamp::from_unix_micros(1_000_000);
    const EXPIRES: Timestamp = Timestamp::from_unix_micros(2_000_000);

    fn fresh() -> TokenState {
        TokenState { expires_at: Some(EXPIRES), rotated: false, revoked: false, user_enabled: true }
    }

    #[test]
    fn a_fresh_token_is_accepted_until_it_expires() {
        assert_eq!(check(Some(fresh()), ISSUED), Ok(()));
        let just_before = EXPIRES.checked_sub(std::time::Duration::from_micros(1)).unwrap();
        assert_eq!(check(Some(fresh()), just_before), Ok(()));
    }

    #[test]
    fn a_token_is_refused_from_its_expiry_on() {
        assert_eq!(check(Some(fresh()), EXPIRES), Err(TokenRefusal::Expired));
    }

    #[test]
    fn an_api_key_never_expires() {
        let key = TokenState { expires_at: None, ..fresh() };
        assert_eq!(check(Some(key), Timestamp::from_unix_micros(i64::MAX)), Ok(()));
    }

    #[test]
    fn each_refusal_is_told_apart() {
        assert_eq!(check(None, ISSUED), Err(TokenRefusal::Unknown));
        let revoked = TokenState { revoked: true, ..fresh() };
        assert_eq!(check(Some(revoked), ISSUED), Err(TokenRefusal::Revoked));
        let rotated = TokenState { rotated: true, ..fresh() };
        assert_eq!(check(Some(rotated), ISSUED), Err(TokenRefusal::Reused));
        let disabled = TokenState { user_enabled: false, ..fresh() };
        assert_eq!(check(Some(disabled), ISSUED), Err(TokenRefusal::UserDisabled));
    }

    #[test]
    fn reuse_is_reported_even_after_expiry_but_not_after_revocation() {
        let rotated = TokenState { rotated: true, ..fresh() };
        assert_eq!(check(Some(rotated), EXPIRES), Err(TokenRefusal::Reused));
        let rotated_and_revoked = TokenState { revoked: true, ..rotated };
        assert_eq!(check(Some(rotated_and_revoked), ISSUED), Err(TokenRefusal::Revoked));
    }
}
