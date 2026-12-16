// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in routes, each a thin call into erpcraft-auth (those of signing in through a
//! provider are in `provider/`, through a directory in `directory/`):
//!
//! - `POST /api/v1/auth/sign-in`: `SignInRequest` (the tenant by name, email, password, and a
//!   second factor's code when the person has one on) gives a `SessionResponse`. The client
//!   address for erpcraft-auth's per-address limit is `ClientAddress`'s: the connection's peer,
//!   or behind a trusted proxy the address `X-Forwarded-For` names (the same address the
//!   rate-limit gate counts). The two-factor key is read only when a code came
//!   (`crate::two_factor::CodeKey`), so whether a file is read never depends on the person; a
//!   wrong password is answered as before, factor or not, since erpcraft-auth looks at the factor
//!   only once the password is right.
//! - `POST /api/v1/auth/refresh`: `RefreshRequest`, with the tenant header, gives a new pair; a
//!   session begun through a directory asks the directory first (`directory/refresh.rs`).
//! - `POST /api/v1/auth/sign-out`: the bearer token (access or refresh) and the tenant header;
//!   revokes the session and answers `204`.
//!
//! None of the three needs an idempotency key: sign-in and refresh each issue new tokens (a
//! replay would hand out spent ones), and signing out twice changes nothing.

use std::net::IpAddr;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use erpcraft_api::{RefreshRequest, SessionResponse, SignInRequest};
use erpcraft_auth::password::Password;
use erpcraft_auth::{AuthError, CredentialRefusal, SecondFactor, SessionTokens, SignIn};
use serde::de::DeserializeOwned;

use super::bearer::bearer_token;
use super::directory::{directory_routes, refresh_tokens};
use super::provider::provider_routes;
use super::tenant::{find_tenant, tenant_from_headers};
use super::time::iso_8601;
use crate::app::AppState;
use crate::edge::{ClientAddress, RequestId};
use crate::respond::{ServerError, empty_response, error_response, ok_response};
use crate::two_factor::CodeKey;

/// The sign-in route.
pub(crate) const SIGN_IN_PATH: &str = "/api/v1/auth/sign-in";
/// The refresh route.
pub(crate) const REFRESH_PATH: &str = "/api/v1/auth/refresh";
/// The sign-out route.
pub(crate) const SIGN_OUT_PATH: &str = "/api/v1/auth/sign-out";

/// The three sign-in routes, and those of signing in through a provider or a directory.
pub(crate) fn auth_routes() -> Router<AppState> {
    Router::new()
        .route(SIGN_IN_PATH, post(sign_in))
        .route(REFRESH_PATH, post(refresh))
        .route(SIGN_OUT_PATH, post(sign_out))
        .merge(provider_routes())
        .merge(directory_routes())
}

async fn sign_in(
    State(state): State<AppState>,
    request_id: RequestId,
    ClientAddress(client): ClientAddress,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(signed_in(&state, client, body).await, &request_id)
}

async fn refresh(
    State(state): State<AppState>,
    request_id: RequestId,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(refreshed(&state, &headers, body).await, &request_id)
}

async fn sign_out(
    State(state): State<AppState>,
    request_id: RequestId,
    headers: HeaderMap,
) -> Response {
    match signed_out(&state, &headers).await {
        Ok(()) => empty_response(StatusCode::NO_CONTENT),
        Err(error) => error_response(&error, &request_id),
    }
}

fn respond(outcome: Result<SessionResponse, ServerError>, request_id: &RequestId) -> Response {
    match outcome {
        Ok(session) => ok_response(StatusCode::OK, session, request_id),
        Err(error) => error_response(&error, request_id),
    }
}

async fn signed_in(
    state: &AppState,
    client: IpAddr,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let SignInRequest { tenant, email, password, code } = read_body(body)?;
    let password = Password::new(password);
    // An unknown tenant reads like a wrong password; erpcraft-auth can't record an attempt
    // for a tenant that does not exist.
    let unknown = AuthError::InvalidCredentials(CredentialRefusal::UnknownEmail);
    let tenant = find_tenant(state.pool(), &tenant).await?.ok_or(ServerError::Auth(unknown))?;
    let key = CodeKey::read(&state.config().sign_in, code.as_deref()).await;
    let second_factor = SecondFactor { code: code.as_deref(), key: key.key() };
    let request = SignIn { email: &email, password, client_address: client, second_factor };
    let signed_in = state.auth().sign_in(tenant, request).await;
    let tokens = signed_in.map_err(|error| key.refusal(error, state.now()))?;
    session_response(&tokens)
}

async fn refreshed(
    state: &AppState,
    headers: &HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let RefreshRequest { refresh_token } = read_body(body)?;
    let tenant = tenant_from_headers(state.pool(), headers).await?;
    let tokens = refresh_tokens(state, tenant, &refresh_token).await?;
    session_response(&tokens)
}

async fn signed_out(state: &AppState, headers: &HeaderMap) -> Result<(), ServerError> {
    let token = bearer_token(headers).ok_or(ServerError::Unauthenticated)?;
    let tenant = tenant_from_headers(state.pool(), headers).await?;
    state.auth().sign_out(tenant, token).await.map_err(|error| from_auth(state, error))
}

/// The text of a sign-in route's body that is not the JSON it takes.
const NOT_THIS_ROUTES_JSON: &str = "The body is not the JSON object this route takes.";

/// A sign-in route's body, read as `T`.
pub(super) fn read_body<T: DeserializeOwned>(
    body: Result<Bytes, BytesRejection>,
) -> Result<T, ServerError> {
    let bytes = body.map_err(ServerError::BodyRejected)?;
    serde_json::from_slice(&bytes)
        .map_err(|source| ServerError::malformed_secret(NOT_THIS_ROUTES_JSON, &source))
}

/// erpcraft-auth's error, a lock's end measured from the clock the service reads.
pub(super) fn from_auth(state: &AppState, error: AuthError) -> ServerError {
    ServerError::from_auth(error, state.now())
}

/// `tokens` as the client gets them.
pub(super) fn session_response(tokens: &SessionTokens) -> Result<SessionResponse, ServerError> {
    Ok(SessionResponse {
        access_token: tokens.access_token.expose().to_owned(),
        access_expires_at: iso_8601(tokens.access_expires_at)?,
        refresh_token: tokens.refresh_token.expose().to_owned(),
        refresh_expires_at: iso_8601(tokens.refresh_expires_at)?,
    })
}
