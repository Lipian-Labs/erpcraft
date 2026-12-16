// SPDX-License-Identifier: AGPL-3.0-only
//! A refresh of a session begun through a tenant's directory asks the directory first whether
//! the account is still open, since there is no password to check: a person whose account was
//! disabled, expired, locked or removed there loses their ERPCraft session at its next refresh,
//! within an access token's lifetime, not twelve hours later.
//!
//! - Open: the refresh goes on, as any other.
//! - Closed or gone: the session ends, and the refresh is refused as revoked.
//! - This server already asks about as many refreshes as it may: refused as too many requests, to
//!   be tried again in a second. The token is not spent, and a client keeps its session.
//! - The directory can't be asked (down, set up wrongly): the refresh goes on, and a warning is logged without any name. A directory that is down must not sign
//!   everybody out; the session still ends at its twelve hours.
//!
//! Every other session refreshes in one step, with no query added
//! (`AuthService::refresh_unless_directory`). A token that is spent, expired or revoked is refused
//! before any directory is asked, so a stolen one can't be used to make this server ask it.

use erpcraft_auth::{
    AuthError, DirectorySession, RefreshStep, SessionTokens, TenantId, TokenRefusal,
};
use erpcraft_directory::AccountState;

use super::failure::DirectoryFailure;
use super::setup::DirectorySetup;
use crate::app::AppState;
use crate::auth::routes::from_auth;
use crate::respond::{ServerError, chain};

/// When a refresh refused because this server is busy may be tried again.
const BUSY_RETRY_SECS: u64 = 1;

/// A new pair for the refresh token `presented` at `tenant`, the directory asked first when its
/// session began there.
///
/// # Errors
/// As `AuthService::refresh`, and the token refused as revoked when the directory says the
/// account is closed or gone.
pub(in crate::auth) async fn refresh_tokens(
    state: &AppState,
    tenant: TenantId,
    presented: &str,
) -> Result<SessionTokens, ServerError> {
    let step = state.auth().refresh_unless_directory(tenant, presented).await;
    let session = match step.map_err(|error| from_auth(state, error))? {
        RefreshStep::Refreshed(tokens) => return Ok(tokens),
        RefreshStep::AskDirectory(session) => session,
    };
    match account_state(state, &session).await {
        Ok(AccountState::Active) => {}
        Ok(AccountState::Ended(_) | AccountState::Missing) => {
            let ended = state.auth().end_directory_session(session).await;
            ended.map_err(|error| from_auth(state, error))?;
            return Err(ServerError::Auth(AuthError::TokenRefused(TokenRefusal::Revoked)));
        }
        Err(DirectoryFailure::Busy) => {
            return Err(ServerError::RateLimited { retry_after_secs: BUSY_RETRY_SECS });
        }
        Err(failure) => {
            let cause = chain(&failure);
            tracing::warn!(
                tenant = tenant.0,
                cause = %cause,
                "a directory session was refreshed without asking the directory"
            );
        }
    }
    state.auth().refresh(tenant, presented).await.map_err(|error| from_auth(state, error))
}

/// What the tenant's directory says of the account of `session`.
async fn account_state(
    state: &AppState,
    session: &DirectorySession,
) -> Result<AccountState, DirectoryFailure> {
    let _place = state.directory_gate().refresh()?;
    let settings = state.auth().sign_in_provider(session.tenant()).await;
    let settings = settings.map_err(DirectoryFailure::Settings)?;
    // The provider changed since the session was looked up: another base or kind has ended the
    // session already (its links went), which the refresh then says.
    let directory = settings
        .as_ref()
        .filter(|settings| settings.issuer == session.issuer)
        .and_then(|settings| settings.directory().map(|directory| (settings, directory)));
    let Some((settings, directory)) = directory else {
        return Err(DirectoryFailure::Changed);
    };
    let setup = DirectorySetup::load(&state.config().sign_in, (settings, directory)).await?;
    let asked = state.directory().account_state(&setup.directory, &setup.access, &session.subject);
    asked.await.map_err(DirectoryFailure::Directory)
}
