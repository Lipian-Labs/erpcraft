// SPDX-License-Identifier: AGPL-3.0-only
//! What happens to every request at the edge: its id, its timeout, the envelope for responses
//! Axum or a layer wrote, the security headers, panics caught, the client's address, and the
//! CORS layer for the browser origins the configuration lists.

mod client_address;
mod cors;
mod layer;
mod request_id;

pub(crate) use client_address::ClientAddress;
pub(crate) use cors::cors_layer;
pub(crate) use layer::{as_envelope, edge, panic_response};
pub(crate) use request_id::{RequestId, is_visible_key};
