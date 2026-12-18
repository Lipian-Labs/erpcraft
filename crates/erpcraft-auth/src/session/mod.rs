// SPDX-License-Identifier: AGPL-3.0-only
//! Sessions: issuing token pairs, authenticating access tokens, exchanging refresh tokens and
//! signing out. The methods are on [`crate::AuthService`].

mod access;
mod issue;
mod refresh;
mod revoke;
pub(crate) mod status;

pub use access::AuthenticatedSession;
pub use issue::SessionTokens;
pub(crate) use issue::{SessionStart, StartedWith, start_session};
pub(crate) use revoke::{
    revoke_other_sessions, revoke_password_sessions, revoke_provider_sessions, revoke_user_sessions,
};
