// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in routes, each a thin call into erpcraft-auth:
//!
//! - `POST /api/v1/auth/sign-in`: `SignInRequest` (the tenant by name, email, password) gives a
//!   `SessionResponse`. The client address for erpcraft-auth's per-address limit is the
//!   connection's peer (`ConnectInfo`); no forwarded header is trusted.
//! - `POST /api/v1/auth/refresh`: `RefreshRequest`, with the tenant header, gives a new pair.
//! - `POST /api/v1/auth/sign-out`: the bearer token (access or refresh) and the tenant header;
//!   revokes the session and answers `204`.
//!
//! None of the three needs an idempotency key: sign-in and refresh each issue new tokens (a
//! replay would hand out spent ones), and signing out twice changes nothing.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use erpcraft_api::{RefreshRequest, SessionResponse, SignInRequest};
use erpcraft_auth::clock::{Clock, SystemClock};
use erpcraft_auth::password::Password;
use erpcraft_auth::{AuthError, CredentialRefusal, SessionTokens, SignIn};
use serde::de::DeserializeOwned;

use super::bearer::bearer_token;
use super::tenant::{find_tenant, tenant_from_headers};
use super::time::iso_8601;
use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::{ServerError, empty_response, error_response, ok_response};

/// The sign-in route.
pub(crate) const SIGN_IN_PATH: &str = "/api/v1/auth/sign-in";
/// The refresh route.
pub(crate) const REFRESH_PATH: &str = "/api/v1/auth/refresh";
/// The sign-out route.
pub(crate) const SIGN_OUT_PATH: &str = "/api/v1/auth/sign-out";

/// The three sign-in routes.
pub(crate) fn auth_routes() -> Router<AppState> {
    Router::new()
        .route(SIGN_IN_PATH, post(sign_in))
        .route(REFRESH_PATH, post(refresh))
        .route(SIGN_OUT_PATH, post(sign_out))
}

async fn sign_in(
    State(state): State<AppState>,
    request_id: RequestId,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(signed_in(&state, peer, body).await, &request_id)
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
    peer: SocketAddr,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let SignInRequest { tenant, email, password } = read_body(body)?;
    let password = Password::new(password);
    // An unknown tenant reads like a wrong password; erpcraft-auth can't record an attempt
    // for a tenant that does not exist.
    let unknown = AuthError::InvalidCredentials(CredentialRefusal::UnknownEmail);
    let tenant = find_tenant(state.pool(), &tenant).await?.ok_or(ServerError::Auth(unknown))?;
    let request = SignIn { email: &email, password, client_address: peer.ip() };
    let tokens = state.auth().sign_in(tenant, request).await.map_err(from_auth)?;
    session_response(&tokens)
}

async fn refreshed(
    state: &AppState,
    headers: &HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let RefreshRequest { refresh_token } = read_body(body)?;
    let tenant = tenant_from_headers(state.pool(), headers).await?;
    let tokens = state
        .auth()
        .refresh(tenant, &refresh_token)
        .await
        .map_err(from_auth)?;
    session_response(&tokens)
}

async fn signed_out(state: &AppState, headers: &HeaderMap) -> Result<(), ServerError> {
    let token = bearer_token(headers).ok_or(ServerError::Unauthenticated)?;
    let tenant = tenant_from_headers(state.pool(), headers).await?;
    state.auth().sign_out(tenant, token).await.map_err(from_auth)
}

/// erpcraft-auth's error, a lock's end measured from the system clock (the service's own clock
/// is private to it; in production both are the system clock).
fn from_auth(error: AuthError) -> ServerError {
    ServerError::from_auth(error, SystemClock.now())
}

fn read_body<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, ServerError> {
    let bytes = body.map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ServerError::PayloadTooLarge
        } else {
            ServerError::BadRequest("The body could not be read.")
        }
    })?;
    serde_json::from_slice(&bytes)
        .map_err(|_| ServerError::BadRequest("The body is not the JSON object this route takes."))
}

fn session_response(tokens: &SessionTokens) -> Result<SessionResponse, ServerError> {
    Ok(SessionResponse {
        access_token: tokens.access_token.expose().to_owned(),
        access_expires_at: iso_8601(tokens.access_expires_at)?,
        refresh_token: tokens.refresh_token.expose().to_owned(),
        refresh_expires_at: iso_8601(tokens.refresh_expires_at)?,
    })
}
