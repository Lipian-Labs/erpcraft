// SPDX-License-Identifier: AGPL-3.0-only
//! One response shape: [`ServerError`] for every failure, `map::api_error` as the one place it
//! becomes what the client sees ([`AgentRefusal`] holds the ones only an agent meets), and the
//! builders that write every body as an envelope. erpcraft-auth's two-factor refusals are
//! mapped in `two_factor.rs`.

mod agent;
mod error;
mod map;
mod reply;
mod two_factor;

pub(crate) use agent::AgentRefusal;
pub(crate) use error::ServerError;
pub(crate) use map::api_error;
pub(crate) use reply::{
    Enveloped, chain, empty_response, envelope_response, error_response, ok_response, set_etag,
};
