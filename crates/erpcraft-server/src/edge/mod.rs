// SPDX-License-Identifier: AGPL-3.0-only
//! What happens to every request at the edge: its id, its timeout, the envelope for responses
//! Axum or a layer wrote, the security headers, panics caught, and the client's address.

mod client_address;
mod layer;
mod request_id;

pub(crate) use client_address::ClientAddress;
pub(crate) use layer::{as_envelope, edge, panic_response};
pub(crate) use request_id::{RequestId, is_visible_key};
