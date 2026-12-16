// SPDX-License-Identifier: AGPL-3.0-only
//! [`two_factor_routes`]: the five routes of a person's own two-factor sign-in, each a thin call
//! into erpcraft-auth, mounted behind the record gate (`crate::app`), with [`Caller`] on top:
//!
//! - `GET /api/v1/two-factor`: whether the factor is on, the recovery codes left, and whether this
//!   server has its key (`is_available`).
//! - `POST /api/v1/two-factor/setup`: `{ current_password? }` gives the secret, in base32 and as
//!   an `otpauth://` address. Needs the key: without it `UNAVAILABLE`, before the password is
//!   looked at.
//! - `POST /api/v1/two-factor/confirm`: `{ code }`, the app's first code, turns the factor on,
//!   ends the person's other sessions and gives the ten recovery codes.
//! - `POST /api/v1/two-factor/recovery-codes`: `{ code }`, from the app or a recovery code, gives
//!   ten new recovery codes; the old ones stop working.
//! - `POST /api/v1/two-factor/disable`: `{ code }`, either kind, turns the factor off; `204`.
//!
//! No idempotency key, as sign-in takes none: nothing secret is kept for a replay, and each route
//! either changes nothing when sent again (a used code is refused) or hands out new codes. The
//! secret and the recovery codes are in the answer only, never in a log line or an error's text.

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use erpcraft_api::{
    RecoveryCodes, TWO_FACTOR_CONFIRM_PATH, TWO_FACTOR_DISABLE_PATH, TWO_FACTOR_PATH,
    TWO_FACTOR_RECOVERY_CODES_PATH, TWO_FACTOR_SETUP_PATH, TwoFactorCodeRequest, TwoFactorSetup,
    TwoFactorSetupRequest, TwoFactorStatus,
};
use erpcraft_auth::password::Password;
use erpcraft_auth::{BeginTwoFactor, UseTwoFactor};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::caller::Caller;
use super::key::{CodeKey, load_key};
use super::refusal::TwoFactorRefusal;
use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::{ServerError, chain, empty_response, error_response, ok_response};

/// The text of a body that is not the JSON object the route takes.
const NOT_THIS_ROUTES_JSON: &str = "The body is not the JSON object this route takes: \
     { \"code\": \"...\" }, or for setting up { \"current_password\": \"...\" } or {}.";

/// The five routes.
pub(crate) fn two_factor_routes() -> Router<AppState> {
    Router::new()
        .route(TWO_FACTOR_PATH, get(status))
        .route(TWO_FACTOR_SETUP_PATH, post(setup))
        .route(TWO_FACTOR_CONFIRM_PATH, post(confirm))
        .route(TWO_FACTOR_RECOVERY_CODES_PATH, post(recovery_codes))
        .route(TWO_FACTOR_DISABLE_PATH, post(disable))
}

async fn status(State(state): State<AppState>, caller: Caller) -> Response {
    respond(status_of(&state, &caller).await, &caller.request_id)
}

async fn setup(
    State(state): State<AppState>,
    caller: Caller,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    respond(set_up(&state, &caller, body).await, &caller.request_id)
}

async fn confirm(
    State(state): State<AppState>,
    caller: Caller,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let outcome = use_code(&state, &caller, (body, Use::Confirm)).await;
    respond(outcome, &caller.request_id)
}

async fn recovery_codes(
    State(state): State<AppState>,
    caller: Caller,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let outcome = use_code(&state, &caller, (body, Use::ReplaceCodes)).await;
    respond(outcome, &caller.request_id)
}

async fn disable(
    State(state): State<AppState>,
    caller: Caller,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    match use_code(&state, &caller, (body, Use::Disable)).await {
        Ok(_) => empty_response(StatusCode::NO_CONTENT),
        Err(error) => error_response(&error, &caller.request_id),
    }
}

/// `outcome` as a `200` envelope, or its error's.
fn respond<T: Serialize>(outcome: Result<T, ServerError>, request_id: &RequestId) -> Response {
    match outcome {
        Ok(data) => ok_response(StatusCode::OK, data, request_id),
        Err(error) => error_response(&error, request_id),
    }
}

/// The caller's state, and whether this server could check a code from an app now.
async fn status_of(state: &AppState, caller: &Caller) -> Result<TwoFactorStatus, ServerError> {
    let status = state.auth().two_factor_status(caller.principal).await;
    let status = status.map_err(|error| ServerError::from_auth(error, state.now()))?;
    let is_available = match load_key(&state.config().sign_in).await {
        Ok(_key) => true,
        Err(failure) => {
            let request_id = caller.request_id.as_str();
            tracing::debug!(request_id, cause = %chain(&failure), "no usable two-factor key");
            false
        }
    };
    Ok(TwoFactorStatus {
        is_on: status.is_on,
        recovery_codes_left: status.recovery_codes_left,
        is_available,
    })
}

/// Begins setting the factor up: the key first, then erpcraft-auth (the current password, the
/// new salt).
async fn set_up(
    state: &AppState,
    caller: &Caller,
    body: Result<Bytes, BytesRejection>,
) -> Result<TwoFactorSetup, ServerError> {
    let TwoFactorSetupRequest { current_password } = read_setup(body)?;
    let key = load_key(&state.config().sign_in).await;
    let key = key.map_err(|failure| ServerError::TwoFactor(TwoFactorRefusal::NotSetUp(failure)))?;
    let request = BeginTwoFactor {
        principal: caller.principal,
        access_token: &caller.access_token,
        current_password: current_password.map(Password::new),
        client_address: caller.client,
        key: &key,
    };
    let begun = state.auth().begin_two_factor(request).await;
    let setup = begun.map_err(|error| ServerError::from_auth(error, state.now()))?;
    Ok(TwoFactorSetup {
        secret: setup.secret_base32().to_owned(),
        otpauth_uri: setup.otpauth_uri().to_owned(),
    })
}

/// What a code is used for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    /// The app's first code, turning the factor on.
    Confirm,
    /// New recovery codes.
    ReplaceCodes,
    /// Turning the factor off.
    Disable,
}

/// Uses the code of `body` for `what`: the recovery codes it gives, if any. The key is read for
/// the code; a recovery code works without it.
async fn use_code(
    state: &AppState,
    caller: &Caller,
    (body, what): (Result<Bytes, BytesRejection>, Use),
) -> Result<Option<RecoveryCodes>, ServerError> {
    let TwoFactorCodeRequest { code } = read_json(body)?;
    let key = CodeKey::read(&state.config().sign_in, Some(&code)).await;
    let request = UseTwoFactor {
        principal: caller.principal,
        access_token: &caller.access_token,
        code: &code,
        client_address: caller.client,
        key: key.key(),
    };
    let auth = state.auth();
    let outcome = match what {
        Use::Confirm => auth.confirm_two_factor(request).await.map(Some),
        Use::ReplaceCodes => auth.replace_recovery_codes(request).await.map(Some),
        Use::Disable => auth.disable_two_factor(request).await.map(|()| None),
    };
    let codes = match outcome {
        Ok(codes) => codes,
        Err(error) => return Err(confirming(key.refusal(error, state.now()), what)),
    };
    Ok(codes.map(|codes| RecoveryCodes { recovery_codes: codes.expose().to_vec() }))
}

/// `error` as a confirmation is answered: there are no recovery codes yet to fall back on, so a
/// code that could not be checked means the factor can't be set up on this server.
fn confirming(error: ServerError, what: Use) -> ServerError {
    match (error, what) {
        (ServerError::TwoFactor(TwoFactorRefusal::CodeUnchecked(failure)), Use::Confirm) => {
            ServerError::TwoFactor(TwoFactorRefusal::NotSetUp(failure))
        }
        (error, _) => error,
    }
}

/// The set-up's body: an empty body is taken as `{}`, for a person with no password.
fn read_setup(body: Result<Bytes, BytesRejection>) -> Result<TwoFactorSetupRequest, ServerError> {
    let bytes = body.map_err(ServerError::BodyRejected)?;
    if bytes.is_empty() {
        return Ok(TwoFactorSetupRequest::default());
    }
    parse(&bytes)
}

/// A body read as `T`.
fn read_json<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, ServerError> {
    parse(&body.map_err(ServerError::BodyRejected)?)
}

fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ServerError> {
    serde_json::from_slice(bytes)
        .map_err(|source| ServerError::malformed_secret(NOT_THIS_ROUTES_JSON, &source))
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorCode;

    use super::*;
    use crate::respond::api_error;
    use crate::two_factor::key::KeyFailure;

    #[test]
    fn an_empty_set_up_body_is_an_empty_object_and_others_must_be_json() {
        let empty = read_setup(Ok(Bytes::new())).unwrap();
        assert_eq!(empty.current_password, None);
        let refused = read_setup(Ok(Bytes::from_static(b"current_password=x")));
        assert!(matches!(refused, Err(ServerError::Malformed { .. })));
        let refused = read_json::<TwoFactorCodeRequest>(Ok(Bytes::new()));
        assert!(matches!(refused, Err(ServerError::Malformed { .. })));
    }

    #[test]
    fn a_code_that_could_not_be_checked_at_confirming_means_not_set_up() {
        let unchecked =
            || ServerError::TwoFactor(TwoFactorRefusal::CodeUnchecked(KeyFailure::Changed));
        let shown = api_error(&confirming(unchecked(), Use::Confirm));
        let not_set_up = TwoFactorRefusal::NotSetUp(KeyFailure::Changed).shown();
        assert_eq!(shown, not_set_up);
        let shown = api_error(&confirming(unchecked(), Use::Disable));
        assert_eq!(shown.code, ErrorCode::Unavailable);
        assert!(shown.message.contains("recovery codes"), "{}", shown.message);
    }

    #[test]
    fn a_malformed_body_says_nothing_of_what_it_held() {
        let body = Bytes::from_static(br#"{"code": 123456}"#);
        let error = read_json::<TwoFactorCodeRequest>(Ok(body)).unwrap_err();
        assert!(!api_error(&error).message.contains("123456"));
        let logged = chain(&error);
        assert!(!logged.contains("123456"), "{logged}");
    }
}
