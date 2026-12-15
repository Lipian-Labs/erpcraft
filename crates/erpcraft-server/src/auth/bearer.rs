// SPDX-License-Identifier: AGPL-3.0-only
//! Who a request speaks for: `Authorization: Bearer <token>` and the tenant header, verified by
//! erpcraft-auth. The token's prefix says whether it is an access token or an API key
//! (`TokenKind::of`); the service checks it within the tenant and returns the `Principal`. Every
//! refusal (no header, no tenant, an unknown tenant, a refresh token, an expired, revoked or
//! unknown token) reads the same to the client.
//!
//! Agent keys are a kind apart: [`authenticate_agent`] takes nothing else, for `/mcp`, and
//! [`authenticate_token`], behind every other route and the change feed, never takes one.

use axum::http::{HeaderMap, header};
use erpcraft_auth::token::TokenKind;
use erpcraft_auth::{AgentKey, AuthError, Principal};

use super::tenant::{find_tenant, tenant_name};
use crate::app::AppState;
use crate::respond::{AgentRefusal, ServerError};

/// The authorization scheme of tokens and API keys.
const BEARER: &str = "bearer";

/// The bearer token in `headers`, if there is one.
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case(BEARER) && !token.is_empty()).then_some(token)
}

/// The principal `headers` authenticate.
///
/// # Errors
/// [`ServerError::Unauthenticated`] or [`ServerError::Auth`] for refused credentials, or a
/// database error.
pub(crate) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Principal, ServerError> {
    let token = bearer_token(headers).ok_or(ServerError::Unauthenticated)?;
    let tenant = tenant_name(headers).ok_or(ServerError::Unauthenticated)?;
    authenticate_token(state, Credentials { tenant: &tenant, token }).await
}

/// A tenant's name (decoded from a request's header, or as the change feed's first message
/// carries it) and a token.
#[derive(Clone, Copy)]
pub(crate) struct Credentials<'a> {
    /// The tenant's name.
    pub(crate) tenant: &'a str,
    /// The access token or API key. Secret: never logged.
    pub(crate) token: &'a str,
}

/// The principal `credentials` authenticate: the one check behind every bearer request and
/// every change-feed connection.
///
/// # Errors
/// [`ServerError::Unauthenticated`] or [`ServerError::Auth`] for refused credentials, or a
/// database error.
pub(crate) async fn authenticate_token(
    state: &AppState,
    Credentials { tenant, token }: Credentials<'_>,
) -> Result<Principal, ServerError> {
    let kind = TokenKind::of(token);
    if !matches!(kind, Some(TokenKind::Access | TokenKind::ApiKey)) {
        return Err(ServerError::Unauthenticated);
    }
    let tenant = find_tenant(state.pool(), tenant).await?.ok_or(ServerError::Unauthenticated)?;
    let verified = match kind {
        Some(TokenKind::ApiKey) => state.auth().authenticate_api_key(tenant, token).await,
        _ => state.auth().authenticate(tenant, token).await,
    };
    verified.map_err(ServerError::Auth)
}

/// The principal and the agent key `headers` authenticate, for `/mcp`, where only an agent key is
/// accepted: an access token or an API key is refused as an unknown key is.
///
/// # Errors
/// [`AgentRefusal::KeyRequired`] for refused credentials, or a database error.
pub(crate) async fn authenticate_agent(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Principal, AgentKey), ServerError> {
    let refused = |cause| ServerError::Agent(AgentRefusal::KeyRequired(cause));
    let token = bearer_token(headers).ok_or_else(|| refused(None))?;
    let tenant = tenant_name(headers).ok_or_else(|| refused(None))?;
    if TokenKind::of(token) != Some(TokenKind::AgentKey) {
        return Err(refused(None));
    }
    let tenant = find_tenant(state.pool(), &tenant).await?.ok_or_else(|| refused(None))?;
    let verified = state.auth().authenticate_agent_key(tenant, token).await;
    verified.map_err(|error| match error {
        AuthError::TokenRefused(_) => refused(Some(error)),
        other => ServerError::Auth(other),
    })
}

/// `true` for the errors that mean "no valid credentials", which count against the client
/// address's rate limit; a database failure does not.
pub(crate) fn is_refused_credential(error: &ServerError) -> bool {
    matches!(
        error,
        ServerError::Unauthenticated
            | ServerError::Auth(AuthError::TokenRefused(_))
            | ServerError::Agent(AgentRefusal::KeyRequired(_))
    )
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn with_authorization(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn the_bearer_scheme_is_read_in_any_case() {
        assert_eq!(bearer_token(&with_authorization("Bearer kat_x")), Some("kat_x"));
        assert_eq!(bearer_token(&with_authorization("bearer  kak_y ")), Some("kak_y"));
    }

    #[test]
    fn other_schemes_and_empty_tokens_are_none() {
        assert_eq!(bearer_token(&with_authorization("Basic dXNlcjpwYXNz")), None);
        assert_eq!(bearer_token(&with_authorization("Bearer ")), None);
        assert_eq!(bearer_token(&with_authorization("Bearer")), None);
        assert_eq!(bearer_token(&HeaderMap::new()), None);
    }
}
