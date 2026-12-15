// SPDX-License-Identifier: AGPL-3.0-only
//! Opaque tokens: access tokens, refresh tokens, API keys, agent keys, and the two that carry a
//! sign-in through a provider, made from the operating system's random source and stored
//! only as hashes, so every one is revocable and a stolen table yields none. No JWTs: there is no
//! signing key to manage or leak.

mod kind;
mod secret;

pub use kind::{
    ACCESS_TOKEN_LIFETIME, PROVIDER_CODE_LIFETIME, PROVIDER_SESSION_LIFETIME,
    PROVIDER_STATE_LIFETIME, REFRESH_TOKEN_LIFETIME, TokenKind,
};
pub use secret::{IssuedToken, TOKEN_BYTES, TokenHash};
