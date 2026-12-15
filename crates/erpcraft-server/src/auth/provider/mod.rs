// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's OpenID Connect provider (`docs/plan.md`, "Signing in
//! through an organisation's directory"). erpcraft-oidc speaks with the provider, erpcraft-auth
//! decides who may sign in and keeps what is under way; this folder is the HTTP between them.
//!
//! - `routes.rs`: what a tenant offers, the start, and the finish: JSON, for the client.
//! - `callback.rs`: where the provider sends the browser back.
//! - `browser.rs`: the callback's two answers: a redirect to the client on the person's own
//!   machine, and a small page for when there is no client to send the browser to.
//! - `setup.rs`: a tenant's provider put together with this server's address and the secret.
//! - `secret.rs`: reading a secret from its file.
//! - `failure.rs`: what goes wrong between this server and a provider.

mod browser;
mod callback;
mod failure;
mod routes;
mod secret;
mod setup;

pub(crate) use failure::ProviderFailure;
pub(super) use routes::provider_routes;
