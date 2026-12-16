// SPDX-License-Identifier: AGPL-3.0-only
//! [`confirm_account`]: a signed-in person's own directory password, checked by the directory
//! before they set two-factor sign-in up. The same steps as a sign-in through the directory
//! (`routes.rs`): the same gate, the same limits, the same task of its own, so a client that goes
//! away leaves nothing under way; but it ends with a proof and starts no session.

use std::net::IpAddr;

use erpcraft_auth::{
    AuthError, BeginDirectorySignIn, DirectoryOutcome, Principal, VerifiedDirectoryAccount,
};
use erpcraft_secrets::Secret;

use super::failure::DirectoryFailure;
use super::routes::{Asked, Typed, ask, failed};
use crate::app::AppState;
use crate::auth::routes::from_auth;
use crate::respond::ServerError;

/// Asks the tenant's directory whether `password` is right for `user_name`, and gives the proof
/// if the account is the one `principal` is linked to. Any refusal reads as a wrong password at
/// sign-in.
pub(crate) async fn confirm_account(
    state: &AppState,
    (principal, client): (Principal, IpAddr),
    (user_name, password): (String, Secret),
) -> Result<VerifiedDirectoryAccount, ServerError> {
    let typed = Typed { tenant: principal.tenant_id, user_name, password, code: None, client };
    let state = state.clone();
    let task = tokio::spawn(async move { ask_and_confirm(&state, principal, typed).await });
    task.await.map_err(|error| failed(DirectoryFailure::Interrupted(error)))?
}

async fn ask_and_confirm(
    state: &AppState,
    principal: Principal,
    typed: Typed,
) -> Result<VerifiedDirectoryAccount, ServerError> {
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
    let finished = state.auth().finish_directory_check(attempt, principal, outcome).await;
    match (finished, asked) {
        (Err(AuthError::DirectoryUnavailable), Err(Asked::Failed(failure))) => Err(failed(failure)),
        (finished, _) => finished.map_err(|error| from_auth(state, error)),
    }
}
