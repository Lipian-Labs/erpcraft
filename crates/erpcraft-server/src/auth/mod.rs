// SPDX-License-Identifier: AGPL-3.0-only
//! Authentication at the edge, through erpcraft-auth: the bearer token and tenant header of
//! every record request, and the sign-in, refresh and sign-out routes. Nothing of erpcraft-auth
//! is re-implemented here; this folder reads headers and bodies and calls its service.

mod bearer;
mod routes;
mod tenant;
mod time;

pub(crate) use bearer::{authenticate, is_refused_credential};
pub(crate) use routes::auth_routes;
pub use tenant::TENANT_HEADER;
