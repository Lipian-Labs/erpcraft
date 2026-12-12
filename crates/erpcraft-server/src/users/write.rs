// SPDX-License-Identifier: AGPL-3.0-only
//! The write pipeline of the user routes, the record writes' own (`crate::records`, `write.rs`):
//! one `SERIALIZABLE` transaction claims the idempotency key, checks the caller's permission,
//! makes the change through erpcraft-auth's `_on` methods with the same transaction, reads the user
//! back and writes the audit row, stores the response under the key and commits. A
//! serialization failure or deadlock, from any of them or from the commit, runs the whole
//! transaction again after a short, growing, jittered wait, a bounded number of times
//! (`RetryPolicy`). A retry with the same key and request replays the stored response.
//!
//! A new password is checked and hashed before the transaction ([`Change`] holds it hashed), so
//! a retried transaction does not hash again and no lock is held while argon2 runs.
//!
//! The retry loop ([`run`]) is the twin of `crate::records`' `write.rs` `run`: a change to one is
//! made to both.

use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_auth::AuthError;
use sqlx::{Postgres, Transaction};

use super::context::UserContext;
use super::create::{NewUserPlan, create_user};
use super::disable::disable_user;
use super::password::{PasswordPlan, record_wrong_current_password, set_password};
use crate::app::AppState;
use crate::db::{begin_serializable, retry_delay};
use crate::idempotency::{self, Claim, Claimed, IdempotencyKey, REQUEST_HASH_BYTES, Reply};
use crate::respond::{ServerError, error_response};

/// What a user route changes.
pub(crate) enum Change {
    /// Create a user, and set their first password if one was given.
    Create(NewUserPlan),
    /// Set the password of the user named.
    Password(PasswordPlan),
    /// Disable the user named.
    Disable {
        /// The user's name, as the path gives it.
        name: String,
    },
}

/// A user write, checked and ready to run as many times as it takes.
pub(crate) struct Plan {
    /// The request's idempotency key.
    pub(crate) key: IdempotencyKey,
    /// What the request is, for telling a retry from another request under the same key; never
    /// covers a password (see `super::create` and `super::password`).
    pub(crate) hash: [u8; REQUEST_HASH_BYTES],
    /// The change.
    pub(crate) change: Change,
}

/// The response to a user write: the stored or replayed reply, or the error. A password write
/// refused for a wrong current password is recorded as a failed sign-in once its transaction
/// has ended (`super::password`).
pub(crate) async fn respond(
    state: &AppState,
    context: &UserContext,
    plan: Result<Plan, ServerError>,
) -> Response {
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => return error_response(&error, &context.request_id),
    };
    match run(state, context, &plan).await {
        Ok((reply, replayed)) => reply.respond(&context.request_id, replayed),
        Err(error) => {
            if let Change::Password(password) = &plan.change {
                record_wrong_current_password(state, context, (password, &error)).await;
            }
            error_response(&error, &context.request_id)
        }
    }
}

/// erpcraft-auth's error, a lock's end measured from the clock the service reads.
pub(crate) fn from_auth(state: &AppState, error: AuthError) -> ServerError {
    ServerError::from_auth(error, state.now())
}

/// An empty `204 No Content`, the reply of a password set and a disable.
pub(crate) fn no_content() -> Reply {
    Reply { status: StatusCode::NO_CONTENT, data: None, location: None }
}

/// Runs the write's transaction until it commits, fails for good, or runs out of retries.
async fn run(
    state: &AppState,
    context: &UserContext,
    plan: &Plan,
) -> Result<(Reply, bool), ServerError> {
    let mut retry: u32 = 0;
    loop {
        match attempt(state, context, plan).await {
            Err(error) if error.is_serialization_failure() => {
                let Some(delay) = retry_delay(&state.config().retry, retry) else {
                    return Err(ServerError::Busy(Box::new(error)));
                };
                tracing::debug!(
                    request_id = %context.request_id.as_str(),
                    retry,
                    "a user write lost a serialization race; running it again"
                );
                tokio::time::sleep(delay).await;
                retry = retry.saturating_add(1);
            }
            outcome => return outcome,
        }
    }
}

/// One run of the write's transaction. Any error drops the transaction, which rolls back the
/// change and the key's claim together.
async fn attempt(
    state: &AppState,
    context: &UserContext,
    plan: &Plan,
) -> Result<(Reply, bool), ServerError> {
    let claim = Claim { principal: context.principal, key: &plan.key, hash: plan.hash };
    let lifetime = state.config().effective_idempotency_lifetime();
    let mut tx = begin_serializable(state.pool()).await.map_err(ServerError::Database)?;
    match idempotency::claim(&mut tx, &claim, lifetime).await? {
        Claimed::Fresh => {}
        Claimed::Replay(reply) => {
            tx.commit().await.map_err(ServerError::Database)?;
            return Ok((reply, true));
        }
        Claimed::Reused => return Err(ServerError::IdempotencyKeyReused),
    }
    let reply = apply(state, &mut tx, (context, &plan.change)).await?;
    idempotency::save(&mut tx, &claim, &reply).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok((reply, false))
}

/// The change itself, in the write's transaction.
async fn apply(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (context, change): (&UserContext, &Change),
) -> Result<Reply, ServerError> {
    let principal = context.principal;
    match change {
        Change::Create(plan) => create_user(state, tx, (principal, plan)).await,
        Change::Password(plan) => set_password(state, tx, (principal, plan)).await,
        Change::Disable { name } => disable_user(state, tx, (principal, name.as_str())).await,
    }
}
