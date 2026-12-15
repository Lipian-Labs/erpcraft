// SPDX-License-Identifier: AGPL-3.0-only
//! The client's three routes, JSON like the other sign-in routes:
//!
//! - `POST /api/v1/auth/methods`: `SignInMethodsRequest` gives what the tenant offers:
//!   passwords, a provider, or both, and whether the provider is signed in at in the browser or
//!   is a directory. An unknown tenant reads like one with passwords only.
//! - `POST /api/v1/auth/provider/start`: `StartProviderSignIn` gives the address at the provider
//!   to open in the browser. An unknown tenant, one without a provider and one whose provider
//!   is a directory are refused alike.
//! - `POST /api/v1/auth/provider/finish`: `FinishProviderSignIn`, the one-time code the browser
//!   brought back and the client's verifier, gives a `SessionResponse` as signing in with a
//!   password does.
//!
//! None needs an idempotency key: starting again makes another sign-in and leaves the first to
//! expire, and a code is good once.

use std::net::IpAddr;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use erpcraft_api::{
    FinishProviderSignIn, PROVIDER_CALLBACK_PATH, PROVIDER_FINISH_PATH, PROVIDER_START_PATH,
    ProviderSignInStarted, SIGN_IN_METHODS_PATH, SessionResponse, SignInMethods,
    SignInMethodsRequest, SignInProvider, SignInProviderKind, StartProviderSignIn, is_client_state,
    is_code_challenge,
};
use erpcraft_auth::{
    AuthError, BeginProviderSignIn, FinishProvider, ProviderKind, SignInProviderSettings, TenantId,
    TokenRefusal,
};
use erpcraft_oidc::AuthorizationRequest;
use serde::Serialize;

use super::callback::callback;
use super::failure::ProviderFailure;
use super::setup::{Setup, unix_time};
use crate::app::AppState;
use crate::auth::iso_8601;
use crate::auth::routes::{from_auth, read_body, session_response};
use crate::auth::tenant::find_tenant;
use crate::edge::{ClientAddress, RequestId};
use crate::respond::{ServerError, error_response, ok_response};

/// The client's three routes and the browser's one.
pub(in crate::auth) fn provider_routes() -> Router<AppState> {
    Router::new()
        .route(SIGN_IN_METHODS_PATH, post(methods))
        .route(PROVIDER_START_PATH, post(start))
        .route(PROVIDER_CALLBACK_PATH, get(callback))
        .route(PROVIDER_FINISH_PATH, post(finish))
}

async fn methods(
    State(state): State<AppState>,
    request_id: RequestId,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(offered(&state, body).await, &request_id)
}

async fn start(
    State(state): State<AppState>,
    request_id: RequestId,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(started(&state, body).await, &request_id)
}

async fn finish(
    State(state): State<AppState>,
    request_id: RequestId,
    ClientAddress(client): ClientAddress,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(finished(&state, client, body).await, &request_id)
}

fn respond<T: Serialize>(outcome: Result<T, ServerError>, request_id: &RequestId) -> Response {
    match outcome {
        Ok(data) => ok_response(StatusCode::OK, data, request_id),
        Err(error) => error_response(&error, request_id),
    }
}

async fn offered(
    state: &AppState,
    body: Result<Bytes, BytesRejection>,
) -> Result<SignInMethods, ServerError> {
    let SignInMethodsRequest { tenant } = read_body(body)?;
    Ok(match provider_of(state, &tenant).await? {
        None => SignInMethods { password: true, provider: None },
        Some((_, settings)) => {
            let kind = match settings.kind {
                ProviderKind::OpenIdConnect { .. } => SignInProviderKind::Browser,
                ProviderKind::Directory(_) => SignInProviderKind::Directory,
            };
            let provider = SignInProvider { label: settings.label, kind };
            SignInMethods { password: settings.password_sign_in, provider: Some(provider) }
        }
    })
}

async fn started(
    state: &AppState,
    body: Result<Bytes, BytesRejection>,
) -> Result<ProviderSignInStarted, ServerError> {
    let request: StartProviderSignIn = read_body(body)?;
    check_start(&request)?;
    // A tenant whose provider is a directory is refused as one with none: there is nothing to
    // open in the browser.
    let (tenant, settings) = provider_of(state, &request.tenant)
        .await?
        .filter(|(_, settings)| is_open_id_connect(settings))
        .ok_or(ServerError::NoSignInProvider)?;
    // Everything the callback will need is looked at now: better refused here, where the client
    // can say so, than after the person has signed in at the provider.
    let setup = Setup::load(&state.config().sign_in, settings).await;
    let setup = setup.map_err(ServerError::SignInProvider)?;
    let found = state.oidc().discover(&setup.provider.issuer, unix_time(state.now())).await;
    let document =
        found.map_err(|error| ServerError::SignInProvider(ProviderFailure::Oidc(error)))?;
    let begin = BeginProviderSignIn {
        issuer: &setup.provider.issuer,
        client_challenge: &request.code_challenge,
        client_state: &request.state,
        return_port: request.port,
    };
    let begun = state.auth().begin_provider_sign_in(tenant, begin).await;
    let begun = begun.map_err(|error| from_auth(state, error))?;
    let authorization_url = document.authorization_url(&AuthorizationRequest {
        client_id: &setup.provider.client_id,
        redirect_uri: &setup.redirect_uri,
        state: &begun.state,
        nonce: &begun.nonce,
        code_verifier: &begun.code_verifier,
    });
    Ok(ProviderSignInStarted { authorization_url, expires_at: iso_8601(begun.expires_at)? })
}

/// Refuses a start whose parts could not bring the browser back to the client.
fn check_start(request: &StartProviderSignIn) -> Result<(), ServerError> {
    if request.port == 0 {
        return Err(ServerError::BadRequest("The port must be the one the client listens on."));
    }
    if !is_client_state(&request.state) {
        return Err(ServerError::BadRequest("The state must be 43 characters of base64url."));
    }
    if !is_code_challenge(&request.code_challenge) {
        return Err(ServerError::BadRequest(
            "The code challenge must be a SHA-256 hash in base64url: 43 characters.",
        ));
    }
    Ok(())
}

async fn finished(
    state: &AppState,
    client: IpAddr,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let FinishProviderSignIn { tenant, code, code_verifier } = read_body(body)?;
    // An unknown tenant reads like an unknown code.
    let tenant = find_tenant(state.pool(), &tenant)
        .await?
        .ok_or(ServerError::CodeRefused(TokenRefusal::Unknown))?;
    let request =
        FinishProvider { code: &code, code_verifier: &code_verifier, client_address: client };
    let finished = state.auth().finish_provider_sign_in(tenant, request).await;
    let tokens = finished.map_err(|error| match error {
        AuthError::TokenRefused(refusal) => ServerError::CodeRefused(refusal),
        other => from_auth(state, other),
    })?;
    session_response(&tokens)
}

/// Whether `settings` are an OpenID Connect provider's, signed in at in the browser.
pub(super) fn is_open_id_connect(settings: &SignInProviderSettings) -> bool {
    matches!(settings.kind, ProviderKind::OpenIdConnect { .. })
}

/// The tenant named `name` and its provider; `None` when there is no such tenant, or it has no
/// provider.
async fn provider_of(
    state: &AppState,
    name: &str,
) -> Result<Option<(TenantId, SignInProviderSettings)>, ServerError> {
    let Some(tenant) = find_tenant(state.pool(), name).await? else {
        return Ok(None);
    };
    let settings = state.auth().sign_in_provider(tenant).await;
    let settings = settings.map_err(|error| from_auth(state, error))?;
    Ok(settings.map(|settings| (tenant, settings)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    fn is_taken(port: u16, (state, code_challenge): (&str, &str)) -> bool {
        let request = StartProviderSignIn {
            tenant: "acme".to_owned(),
            port,
            state: state.to_owned(),
            code_challenge: code_challenge.to_owned(),
        };
        check_start(&request).is_ok()
    }

    #[test]
    fn a_start_names_a_port_a_state_and_a_challenge_of_the_right_shape() {
        assert!(is_taken(49_152, (GOOD, GOOD)));
        assert!(!is_taken(0, (GOOD, GOOD)));
        assert!(!is_taken(49_152, ("short", GOOD)));
        assert!(!is_taken(49_152, (GOOD, "short")));
        assert!(!is_taken(49_152, (&GOOD.replace('-', "&"), GOOD)));
    }
}
