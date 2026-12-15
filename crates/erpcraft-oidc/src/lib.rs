// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in at an organisation's OpenID Connect provider (#102): the protocol, and nothing
//! else. No database, no routes and no session: `erpcraft-server` calls this crate between
//! `erpcraft-auth`'s record of a sign-in begun and the session it makes.
//!
//! - [`OidcClient::discover`] reads the provider's published document ([`ProviderDocument`]),
//!   which gives the address to send the browser to
//!   ([`ProviderDocument::authorization_url`]): the authorization code flow with PKCE.
//! - [`OidcClient::redeem`] exchanges the code the provider sent back for an id token, checks
//!   the token in full and gives the [`Identity`] it vouches for.
//!
//! The time is the caller's ([`UnixTime`]), so tests move it instead of sleeping. Errors say what
//! failed and never hold a token, a code, a secret, a nonce or a verifier ([`OidcError`]).

mod address;
mod cache;
mod client;
mod crypto;
mod document;
mod error;
mod exchange;
mod http;
mod keys;
mod secret;
mod time;
mod token;

pub use address::{InvalidOrigin, web_origin};
pub use client::{OidcClient, Provider, Redemption};
pub use document::{AuthorizationRequest, ProviderDocument};
pub use error::{OidcError, OidcErrorKind, Resource, TokenRefusal};
pub use http::HttpLimits;
pub use secret::ClientSecret;
pub use time::UnixTime;
pub use token::{Identity, SubjectSource};
