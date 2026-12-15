// SPDX-License-Identifier: AGPL-3.0-only
//! The kinds of opaque token, how each is written and how long each lives.
//!
//! Every token is a prefix naming its kind and 64 lower-case hexadecimal digits (32 random
//! bytes). The prefix lets a server, a log scrubber or a secret scanner tell an ERPCraft token at a
//! glance, and makes a token of one kind useless as another: it is part of what is hashed.

use std::time::Duration;

/// How long an access token is accepted after it is issued: 15 minutes.
pub const ACCESS_TOKEN_LIFETIME: Duration = Duration::from_mins(15);

/// How long a refresh token can be exchanged after it is issued: 7 days.
pub const REFRESH_TOKEN_LIFETIME: Duration = Duration::from_hours(168);

/// How long a session started through a tenant's provider lasts at most, refreshed or not: 12
/// hours. Whoever is removed from the organisation's directory is out by then.
pub const PROVIDER_SESSION_LIFETIME: Duration = Duration::from_hours(12);

/// How long a user may take at the provider: 10 minutes.
pub const PROVIDER_STATE_LIFETIME: Duration = Duration::from_mins(10);

/// How long a one-time code waits for its client: 60 seconds.
pub const PROVIDER_CODE_LIFETIME: Duration = Duration::from_secs(60);

/// What a token is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// Sent with each request; lives [`ACCESS_TOKEN_LIFETIME`].
    Access,
    /// Exchanged once for a new pair; lives [`REFRESH_TOKEN_LIFETIME`].
    Refresh,
    /// Sent with each request by a station or an integration; lives until revoked.
    ApiKey,
    /// Sent with each request by an AI agent, to the MCP endpoint only; lives until revoked.
    AgentKey,
    /// In the `state` sent to a tenant's provider; comes back once, within
    /// [`PROVIDER_STATE_LIFETIME`].
    ProviderState,
    /// Handed to the client by the browser after a sign-in at the provider and exchanged once for
    /// a session; lives [`PROVIDER_CODE_LIFETIME`].
    ProviderCode,
}

impl TokenKind {
    /// Every kind, for finding a token's kind by its prefix.
    const ALL: [Self; 6] = [
        Self::Access,
        Self::Refresh,
        Self::ApiKey,
        Self::AgentKey,
        Self::ProviderState,
        Self::ProviderCode,
    ];

    /// The text every token of this kind starts with.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Access => "kat_",
            Self::Refresh => "krt_",
            Self::ApiKey => "kak_",
            Self::AgentKey => "kag_",
            Self::ProviderState => "kps_",
            Self::ProviderCode => "kpc_",
        }
    }

    /// The kind whose prefix `presented` starts with, if any.
    pub fn of(presented: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| presented.starts_with(kind.prefix()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifetimes_are_fifteen_minutes_and_seven_days() {
        assert_eq!(ACCESS_TOKEN_LIFETIME.as_secs(), 15 * 60);
        assert_eq!(REFRESH_TOKEN_LIFETIME.as_secs(), 7 * 24 * 60 * 60);
    }

    #[test]
    fn a_sign_in_through_a_provider_has_ten_minutes_one_minute_and_twelve_hours() {
        assert_eq!(PROVIDER_STATE_LIFETIME.as_secs(), 600);
        assert_eq!(PROVIDER_CODE_LIFETIME.as_secs(), 60);
        assert_eq!(PROVIDER_SESSION_LIFETIME.as_secs(), 43_200);
    }

    #[test]
    fn a_kind_is_found_by_its_prefix() {
        for kind in TokenKind::ALL {
            assert_eq!(TokenKind::of(&format!("{}abc", kind.prefix())), Some(kind));
        }
        assert_eq!(TokenKind::of("Bearer kat_abc"), None);
    }
}
