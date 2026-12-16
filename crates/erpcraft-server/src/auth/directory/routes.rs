// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /api/v1/auth/directory/sign-in`: `DirectorySignInRequest` (the tenant by name, the
//! directory user name and password) gives a `SessionResponse`, as signing in with a password
//! does. No idempotency key, for the same reason.
//!
//! In three steps, so that no transaction or lock is held while the directory is asked:
//! erpcraft-auth begins the sign-in (the limits, and a row that counts as a failure meanwhile),
//! this server asks the directory with the settings the begun sign-in holds, and erpcraft-auth
//! finishes it with the answer. The steps after the body is read run on a task of their own: a
//! client that hangs up does not leave a sign-in begun and never finished.
//!
//! The password is a `Secret` from the moment the body is read, and is never logged; neither is
//! the user name, nor a second factor's code. The code goes to erpcraft-auth's finish step, which
//! looks at the person's factor only once the directory has said the password is right, so a
//! wrong password reads the same whether or not the person has one; the two-factor key is read
//! only when a code came (`crate::two_factor::CodeKey`). An unknown tenant reads like a wrong password; a tenant whose provider is not a
//! directory, or that has none, is `NOT_FOUND`.

use std::net::IpAddr;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use erpcraft_api::{DIRECTORY_SIGN_IN_PATH, DirectorySignInRequest, SessionResponse};
use erpcraft_auth::{
    AuthError, BeginDirectorySignIn, CredentialRefusal, DirectoryAttempt, DirectoryOutcome,
    ProviderIdentity, SecondFactor, SessionTokens, TenantId,
};
use erpcraft_directory::{Credentials, DirectoryError};
use erpcraft_secrets::Secret;

use super::failure::DirectoryFailure;
use super::setup::DirectorySetup;
use crate::app::AppState;
use crate::auth::routes::{from_auth, read_body, session_response};
use crate::auth::tenant::find_tenant;
use crate::edge::{ClientAddress, RequestId};
use crate::respond::{ServerError, error_response, ok_response};
use crate::two_factor::CodeKey;

/// The directory's sign-in route.
pub(in crate::auth) fn directory_routes() -> Router<AppState> {
    Router::new().route(DIRECTORY_SIGN_IN_PATH, post(sign_in))
}

async fn sign_in(
    State(state): State<AppState>,
    request_id: RequestId,
    ClientAddress(client): ClientAddress,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    match signed_in(state, client, body).await {
        Ok(session) => ok_response(StatusCode::OK, session, &request_id),
        Err(error) => error_response(&error, &request_id),
    }
}

/// What one person typed, and where from.
pub(super) struct Typed {
    pub(super) tenant: TenantId,
    pub(super) user_name: String,
    pub(super) password: Secret,
    /// A second factor's code, if one came. Secret: never logged.
    pub(super) code: Option<Secret>,
    pub(super) client: IpAddr,
}

async fn signed_in(
    state: AppState,
    client: IpAddr,
    body: Result<Bytes, BytesRejection>,
) -> Result<SessionResponse, ServerError> {
    let DirectorySignInRequest { tenant, user_name, password, code } = read_body(body)?;
    let (password, code) = (Secret::new(password), code.map(Secret::new));
    // As for a password: erpcraft-auth can't record an attempt for a tenant that does not exist.
    let unknown = AuthError::InvalidCredentials(CredentialRefusal::UnknownEmail);
    let tenant = find_tenant(state.pool(), &tenant).await?.ok_or(ServerError::Auth(unknown))?;
    let typed = Typed { tenant, user_name, password, code, client };
    let task = tokio::spawn(async move { ask_and_finish(&state, typed).await });
    let tokens = task.await.map_err(|error| failed(DirectoryFailure::Interrupted(error)))??;
    session_response(&tokens)
}

/// The three steps: begin, ask the directory, finish.
async fn ask_and_finish(state: &AppState, typed: Typed) -> Result<SessionTokens, ServerError> {
    // Taken before anything is recorded: a sign-in refused as busy counts for nobody.
    let _place = state.directory_gate().sign_in().map_err(failed)?;
    let begin = BeginDirectorySignIn { user_name: &typed.user_name, client_address: typed.client };
    let begun = state.auth().begin_directory_sign_in(typed.tenant, begin).await;
    let attempt = begun.map_err(|error| from_auth(state, error))?;
    let asked = ask(state, &attempt, &typed).await;
    let outcome = match &asked {
        Ok(identity) => DirectoryOutcome::Verified(identity),
        Err(Asked::Refused) => DirectoryOutcome::Refused,
        Err(Asked::Failed(_)) => DirectoryOutcome::Unavailable,
    };
    let code = typed.code.as_ref().map(Secret::expose);
    let key = CodeKey::read(&state.config().sign_in, code).await;
    let second_factor = SecondFactor { code, key: key.key() };
    let finished = state.auth().finish_directory_sign_in(attempt, outcome, second_factor).await;
    match (finished, asked) {
        // The directory's own failure says more than "unavailable" does.
        (Err(AuthError::DirectoryUnavailable), Err(Asked::Failed(failure))) => Err(failed(failure)),
        (Err(error @ AuthError::SecondFactorUnavailable), _) => {
            Err(key.refusal(error, state.now()))
        }
        (finished, _) => finished.map_err(|error| from_auth(state, error)),
    }
}

/// What came of asking the directory, short of the person it vouched for.
pub(super) enum Asked {
    /// The person's own doing: a wrong name or password, a closed account.
    Refused,
    /// The directory could not be asked, or not as this server is set up.
    Failed(DirectoryFailure),
}

/// Asks the directory of `attempt` whether `typed` is right, and who it is.
pub(super) async fn ask(
    state: &AppState,
    attempt: &DirectoryAttempt,
    typed: &Typed,
) -> Result<ProviderIdentity, Asked> {
    let settings = attempt.settings();
    // begin_directory_sign_in only begins at a directory, so this is never `None`.
    let directory = attempt.directory().ok_or(Asked::Failed(DirectoryFailure::UnknownWord))?;
    let setup = DirectorySetup::load(&state.config().sign_in, (settings, directory)).await;
    let setup = setup.map_err(Asked::Failed)?;
    let credentials = Credentials { user_name: &typed.user_name, password: &typed.password };
    let signed_in = state.directory().sign_in(&setup.directory, &setup.access, credentials).await;
    match signed_in {
        Ok(account) => Ok(ProviderIdentity {
            issuer: settings.issuer.clone(),
            subject: account.id,
            verified_email: account.email,
        }),
        Err(DirectoryError::Refused(refusal)) => {
            // Why, for an administrator; never who.
            tracing::debug!(tenant = typed.tenant.0, %refusal, "a directory refused a sign-in");
            Err(Asked::Refused)
        }
        Err(error) => Err(Asked::Failed(DirectoryFailure::Directory(error))),
    }
}

pub(super) fn failed(failure: DirectoryFailure) -> ServerError {
    ServerError::SignInDirectory(failure)
}
