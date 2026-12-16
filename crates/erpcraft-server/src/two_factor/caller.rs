// SPDX-License-Identifier: AGPL-3.0-only
//! [`Caller`]: who asks a two-factor route. The record gate has already authenticated the request
//! (the bearer token, the tenant header, the principal's limits and its write limit) and handed
//! over the principal; here the credential must also be an access token, a signed-in person's
//! session. An API key is refused: a key handed to a program must not turn a person's factor on
//! or off. Agent keys never pass the record gate. The token itself names the session that stays
//! when turning the factor on ends the person's others; erpcraft-auth checks it again inside its
//! transaction.

use std::net::IpAddr;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::Response;
use erpcraft_auth::Principal;
use erpcraft_auth::token::TokenKind;

use super::refusal::TwoFactorRefusal;
use crate::app::AppState;
use crate::auth::bearer_token;
use crate::edge::{ClientAddress, RequestId};
use crate::respond::{ServerError, error_response};

/// A signed-in person asking a two-factor route.
pub(super) struct Caller {
    /// The request's id.
    pub(super) request_id: RequestId,
    /// Who asks, as the record gate authenticated them.
    pub(super) principal: Principal,
    /// Their access token. Secret: never logged.
    pub(super) access_token: String,
    /// The address the request came from, for erpcraft-auth's limits.
    pub(super) client: IpAddr,
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        let request_id = RequestId::of(&parts.extensions);
        let ClientAddress(client) = ClientAddress::from_request_parts(parts, state).await?;
        match read(parts) {
            Ok((principal, access_token)) => {
                Ok(Self { request_id, principal, access_token, client })
            }
            Err(error) => Err(error_response(&error, &request_id)),
        }
    }
}

/// The principal and the access token of the request.
fn read(parts: &Parts) -> Result<(Principal, String), ServerError> {
    let principal =
        parts.extensions.get::<Principal>().copied().ok_or(ServerError::Unauthenticated)?;
    let token = bearer_token(&parts.headers).ok_or(ServerError::Unauthenticated)?;
    if TokenKind::of(token) != Some(TokenKind::Access) {
        return Err(ServerError::TwoFactor(TwoFactorRefusal::SessionOnly));
    }
    Ok((principal, token.to_owned()))
}
