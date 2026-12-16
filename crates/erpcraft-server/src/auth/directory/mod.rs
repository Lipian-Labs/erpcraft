// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's LDAP directory (`docs/plan.md`, "Signing in through an
//! organisation's directory"). erpcraft-directory speaks with the directory, erpcraft-auth
//! decides who may sign in and keeps what is under way; this folder is the HTTP between them.
//!
//! - `routes.rs`: the sign-in route.
//! - `refresh.rs`: a refresh of a directory session, which asks the directory first.
//! - `setup.rs`: a tenant's directory put together with the secrets this server keeps.
//! - `gate.rs`: at most 32 directory requests at a time on this server.
//! - `failure.rs`: what goes wrong between this server and a directory.

mod confirm;
mod failure;
mod gate;
mod refresh;
mod routes;
mod setup;

pub(crate) use confirm::confirm_account;
pub(crate) use failure::DirectoryFailure;
pub(crate) use gate::DirectoryGate;
pub(super) use refresh::refresh_tokens;
pub(super) use routes::directory_routes;
