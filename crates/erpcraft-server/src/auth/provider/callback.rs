// SPDX-License-Identifier: AGPL-3.0-only
//! `GET /api/v1/auth/provider/callback`: where the provider sends the browser back, with a code
//! or an error, and the state this server gave it.
//!
//! The state is spent first, whatever comes with it: it says which tenant and which client this
//! sign-in belongs to, and it works once. Then the provider's code is exchanged, the id token
//! checked, and erpcraft-auth decides whether the person has an account. The browser goes on to
//! the client with a one-time code, or with one word for what went wrong; the cause is in the
//! log, with the request id. What the provider says of its own error goes to neither.

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use erpcraft_api::ProviderSignInError;
use erpcraft_auth::token::IssuedToken;
use erpcraft_auth::{AuthError, PendingProviderSignIn, ProviderIdentity};
use erpcraft_oidc::{Redemption, TokenRefusal};
use serde::Deserialize;
use thiserror::Error;

use super::browser::{Page, WaitingClient};
use super::failure::ProviderFailure;
use super::routes::is_open_id_connect;
use super::setup::{Setup, unix_time};
use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::chain;

/// The provider failed.
const SERVER_ERROR: &str = "server_error";
/// The provider is overloaded or being repaired.
const TEMPORARILY_UNAVAILABLE: &str = "temporarily_unavailable";

/// The errors a provider may send (RFC 6749, section 4.1.2.1, and OpenID Connect Core 1.0,
/// section 3.1.2.6): the only words of its answer that are logged.
const PROVIDER_ERRORS: [&str; 11] = [
    "access_denied",
    "account_selection_required",
    "consent_required",
    "interaction_required",
    "invalid_request",
    "invalid_scope",
    "login_required",
    SERVER_ERROR,
    TEMPORARILY_UNAVAILABLE,
    "unauthorized_client",
    "unsupported_response_type",
];

/// What the log says for an error that is none of [`PROVIDER_ERRORS`].
const UNKNOWN_ERROR: &str = "an error of its own";

/// What the provider sends with the browser. It holds the code, so it has no `Debug`.
#[derive(Deserialize)]
pub(super) struct Answer {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

/// Why a sign-in that this server did start came to nothing.
#[derive(Debug, Error)]
enum CallbackFailure {
    /// The answer says it comes from another provider (RFC 9207).
    #[error("the answer is not from the provider that was asked")]
    OtherProvider(#[source] TokenRefusal),
    /// The provider sent an error instead of a code.
    #[error("the provider answered with {0}")]
    ProviderSaid(&'static str),
    /// Neither a code nor an error.
    #[error("the provider sent no code")]
    NoCode,
    /// The tenant's provider was changed or removed while the person was signing in.
    #[error("the tenant's provider was changed since this sign-in started")]
    ProviderChanged,
    /// The provider could not be used, or the code or the token was refused.
    #[error("the code was not exchanged for an identity")]
    Provider(#[source] ProviderFailure),
    /// The sign-in service refused the person, or failed.
    #[error("the sign-in service did not accept the identity")]
    Auth(#[source] AuthError),
}

impl CallbackFailure {
    /// The one word the client gets.
    fn shown(&self) -> ProviderSignInError {
        match self {
            Self::ProviderSaid(SERVER_ERROR | TEMPORARILY_UNAVAILABLE) => {
                ProviderSignInError::Unavailable
            }
            Self::OtherProvider(_) | Self::NoCode | Self::ProviderSaid(_) => {
                ProviderSignInError::Refused
            }
            // The tenant's provider was changed or removed while the person was signing in.
            Self::ProviderChanged | Self::Auth(AuthError::NoSignInProvider) => {
                ProviderSignInError::Expired
            }
            Self::Provider(failure) if failure.is_refusal() => ProviderSignInError::Refused,
            Self::Auth(AuthError::ProviderAccountNotLinked) => ProviderSignInError::NotLinked,
            Self::Auth(AuthError::TokenRefused(_)) => ProviderSignInError::Expired,
            Self::Auth(AuthError::InvalidCredentials(_)) => ProviderSignInError::Refused,
            Self::Provider(_) | Self::Auth(_) => ProviderSignInError::Unavailable,
        }
    }
}

/// The callback. A `HEAD` is refused: answered like the `GET`, it would spend the state.
pub(super) async fn callback(
    State(state): State<AppState>,
    request_id: RequestId,
    method: Method,
    answer: Result<Query<Answer>, QueryRejection>,
) -> Response {
    if method == Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "GET")]).into_response();
    }
    let request_id = request_id.as_str();
    let Ok(Query(answer)) = answer else {
        tracing::warn!(request_id, "a provider sign-in came back with an unreadable query");
        return Page::Expired.response();
    };
    let Some(provider_state) = answer.state.as_deref() else {
        tracing::warn!(request_id, "a provider sign-in came back without a state");
        return Page::Expired.response();
    };
    match state.auth().take_provider_sign_in(provider_state).await {
        Ok(pending) => taken(&state, (&pending, &answer), request_id).await,
        Err(error) => not_taken(&error, request_id),
    }
}

/// The page for a state that could not be taken.
fn not_taken(error: &AuthError, request_id: &str) -> Response {
    if let AuthError::TokenRefused(refusal) = error {
        tracing::warn!(request_id, ?refusal, "a provider sign-in's state was refused");
        return Page::Expired.response();
    }
    let cause = chain(error);
    tracing::error!(request_id, cause = %cause, "a provider sign-in could not be looked up");
    Page::Unavailable.response()
}

/// Sends the browser back to the client of `pending`, with a code or a word.
async fn taken(
    state: &AppState,
    (pending, answer): (&PendingProviderSignIn, &Answer),
    request_id: &str,
) -> Response {
    let client = WaitingClient { port: pending.return_port, state: &pending.client_state };
    let failure = match accepted(state, pending, answer).await {
        Ok(code) => return client.redirect(Ok(code.expose())),
        Err(failure) => failure,
    };
    let (shown, cause, tenant) = (failure.shown(), chain(&failure), pending.tenant.0);
    if matches!(shown, ProviderSignInError::Unavailable) {
        tracing::error!(request_id, tenant, cause = %cause, "a provider sign-in failed");
    } else {
        tracing::warn!(request_id, tenant, cause = %cause, "a provider sign-in was refused");
    }
    client.redirect(Err(shown))
}

/// The client's one-time code, once the provider has vouched for the person and erpcraft-auth
/// has found their account.
async fn accepted(
    state: &AppState,
    pending: &PendingProviderSignIn,
    answer: &Answer,
) -> Result<IssuedToken, CallbackFailure> {
    let oidc = |error| CallbackFailure::Provider(ProviderFailure::Oidc(error));
    let settings = state.auth().sign_in_provider(pending.tenant).await;
    let settings = settings
        .map_err(CallbackFailure::Auth)?
        .filter(|settings| settings.issuer == pending.issuer && is_open_id_connect(settings))
        .ok_or(CallbackFailure::ProviderChanged)?;
    let now = unix_time(state.now());
    let document = state.oidc().discover(&pending.issuer, now).await.map_err(oidc)?;
    document.check_answer_issuer(answer.iss.as_deref()).map_err(CallbackFailure::OtherProvider)?;
    let code = code_of(answer)?;
    let setup = Setup::load(&state.config().sign_in, settings).await;
    let setup = setup.map_err(CallbackFailure::Provider)?;
    let redemption = Redemption {
        code,
        redirect_uri: &setup.redirect_uri,
        code_verifier: &pending.code_verifier,
        nonce: &pending.nonce,
        client_secret: &setup.client_secret,
    };
    let identity = state.oidc().redeem(&setup.provider, &redemption, now).await.map_err(oidc)?;
    let identity = ProviderIdentity {
        issuer: identity.issuer,
        subject: identity.subject,
        verified_email: identity.verified_email,
    };
    let accepted = state.auth().accept_provider_identity(pending, &identity).await;
    accepted.map_err(CallbackFailure::Auth)
}

/// The provider's code; an error it sent counts first.
fn code_of(answer: &Answer) -> Result<&str, CallbackFailure> {
    if let Some(error) = answer.error.as_deref() {
        let known = PROVIDER_ERRORS.into_iter().find(|known| *known == error);
        return Err(CallbackFailure::ProviderSaid(known.unwrap_or(UNKNOWN_ERROR)));
    }
    answer.code.as_deref().filter(|code| !code.is_empty()).ok_or(CallbackFailure::NoCode)
}

#[cfg(test)]
mod tests {
    use erpcraft_oidc::{OidcError, Resource};

    use super::*;

    fn answer(code: Option<&str>, error: Option<&str>) -> Answer {
        let owned = |text: Option<&str>| text.map(str::to_owned);
        Answer { state: None, code: owned(code), error: owned(error), iss: None }
    }

    /// Why `answer` gives no code.
    fn failure(answer: &Answer) -> CallbackFailure {
        code_of(answer).expect_err("the answer gives no code")
    }

    #[test]
    fn a_providers_error_is_a_refusal_and_its_own_words_are_not_kept() {
        let denied = failure(&answer(Some("c"), Some("access_denied")));
        assert!(matches!(denied, CallbackFailure::ProviderSaid("access_denied")));
        let odd = failure(&answer(None, Some("<script>alert(1)</script>")));
        assert!(!chain(&odd).contains("script"), "{odd}");
        assert!(matches!(odd.shown(), ProviderSignInError::Refused));
        let down = failure(&answer(None, Some("temporarily_unavailable")));
        assert!(matches!(down.shown(), ProviderSignInError::Unavailable));
        assert!(matches!(failure(&answer(None, None)), CallbackFailure::NoCode));
        assert!(matches!(failure(&answer(Some(""), None)), CallbackFailure::NoCode));
        assert!(matches!(code_of(&answer(Some("c"), None)), Ok("c")));
    }

    #[test]
    fn each_failure_has_its_word() {
        let oidc = |error| CallbackFailure::Provider(ProviderFailure::Oidc(error));
        let closed = AuthError::Database(sqlx::Error::PoolClosed);
        let table = [
            (CallbackFailure::OtherProvider(TokenRefusal::WrongIssuer), "refused"),
            (CallbackFailure::ProviderChanged, "expired"),
            (oidc(OidcError::CodeRefused), "refused"),
            (oidc(OidcError::Token(TokenRefusal::WrongNonce)), "refused"),
            (oidc(OidcError::ClientRefused), "unavailable"),
            (oidc(OidcError::Paused(Resource::Keys)), "unavailable"),
            (CallbackFailure::Provider(ProviderFailure::NoPublicUrl), "unavailable"),
            (CallbackFailure::Auth(AuthError::ProviderAccountNotLinked), "not_linked"),
            (CallbackFailure::Auth(closed), "unavailable"),
        ];
        for (failure, expected) in table {
            let response = WaitingClient { port: 1, state: "s" }.redirect(Err(failure.shown()));
            let address = response.headers()[header::LOCATION].to_str().unwrap();
            assert!(address.ends_with(&format!("&error={expected}")), "{failure:?}: {address}");
        }
    }
}
