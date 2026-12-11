// SPDX-License-Identifier: AGPL-3.0-only
//! What happens to every request at the edge: its id, its timeout, the envelope for responses
//! Axum or a layer wrote, the security headers, and panics caught.

mod layer;
mod request_id;

pub(crate) use layer::{edge, panic_response};
pub(crate) use request_id::{RequestId, is_visible_key};
