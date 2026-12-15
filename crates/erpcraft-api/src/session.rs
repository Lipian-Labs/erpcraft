// SPDX-License-Identifier: AGPL-3.0-only
//! The bodies of the sign-in routes: `POST /api/v1/auth/sign-in`, `/auth/refresh` and
//! `/auth/sign-out` (the last has no body and answers `204`).

use serde::{Deserialize, Serialize};

/// What a client sends to sign in. The tenant is named because an email is unique only within
/// one.
#[derive(Clone, Serialize, Deserialize)]
pub struct SignInRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The email as typed.
    pub email: String,
    /// The password as typed.
    pub password: String,
}

/// What a client sends to exchange its refresh token for a new pair.
#[derive(Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    /// The refresh token of the last [`SessionResponse`]; it works once.
    pub refresh_token: String,
}

/// A fresh pair of tokens. Times are ISO 8601 in UTC (`2026-01-15T09:30:00Z`).
#[derive(Clone, Serialize, Deserialize)]
pub struct SessionResponse {
    /// Sent as `Authorization: Bearer <token>` until `access_expires_at`.
    pub access_token: String,
    /// When the access token stops being accepted.
    pub access_expires_at: String,
    /// Exchanged once, before `refresh_expires_at`, for a new pair.
    pub refresh_token: String,
    /// When the refresh token can no longer be exchanged.
    pub refresh_expires_at: String,
}

/// A `Debug` that names the type and nothing in it, for the bodies that hold secrets.
macro_rules! redacted_debug {
    ($($name:ident),+) => {$(
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}
pub(crate) use redacted_debug;

// The three hold secrets.
redacted_debug!(SignInRequest, RefreshRequest, SessionResponse);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_no_secret() {
        let request = SignInRequest {
            tenant: "acme".to_owned(),
            email: "a@example.com".to_owned(),
            password: "correct horse".to_owned(),
        };
        let shown = format!("{request:?}");
        assert!(!shown.contains("horse") && !shown.contains("example"), "{shown}");
    }
}
