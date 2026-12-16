// SPDX-License-Identifier: AGPL-3.0-only
//! Authentication at the edge, through erpcraft-auth: the bearer token and tenant header of
//! every record request and of every agent's, the sign-in, refresh and sign-out routes, and
//! signing in through an organisation's provider (`provider/`) or its directory (`directory/`).
//! Nothing of erpcraft-auth is re-implemented here; this folder reads headers and bodies and
//! calls its service.

mod bearer;
mod directory;
mod provider;
mod routes;
mod tenant;
mod time;

pub(crate) use bearer::{
    Credentials, authenticate, authenticate_agent, authenticate_token, bearer_token,
    is_refused_credential,
};
pub(crate) use directory::{DirectoryFailure, DirectoryGate, confirm_account};
pub use erpcraft_api::TENANT_HEADER;
pub(crate) use provider::ProviderFailure;
pub(crate) use routes::auth_routes;
pub(crate) use time::iso_8601;
