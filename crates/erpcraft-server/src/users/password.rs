// SPDX-License-Identifier: AGPL-3.0-only
//! `PUT /api/v1/users/{name}/password`: sets a user's password through erpcraft-auth's
//! `set_password_on`, which refuses a password outside the policy (12 to 128 characters, 422
//! naming `password`) and revokes every session the user has: their access and refresh tokens
//! stop working at once (their API keys do not, as erpcraft-auth keeps them), so a password
//! change signs them out everywhere, the caller's own sessions included when they set their own.
//! A sign-in in progress with the old password is stopped too: erpcraft-auth locks the user's
//! row first, and a sign-in re-checks the stored hash under a conflicting lock, so it is either
//! refused or its session is revoked here (a write that waited for it fails with a
//! serialization failure and runs again). Answers `204 No Content`.
//!
//! - **Users changing their own password** must give `current_password`, whatever rights they
//!   also have on their own record (a System Manager too): a stolen access token alone must not
//!   become a permanent takeover. Without it the answer is 422 naming `current_password`; a wrong
//!   one is refused exactly as a wrong password at sign-in (401 `UNAUTHENTICATED`, "Invalid
//!   credentials"), through erpcraft-auth's `verify_current_password_on`. A wrong current
//!   password is not counted against the sign-in limits: a failure recorded in the write's
//!   transaction rolls back with it, and recording it in a transaction of its own would split
//!   the check from the write. Guessing is bounded by the write rate limit (and each guess costs
//!   an argon2id verification).
//! - **Someone else's password** needs Write on that user's record (an administrator's reset);
//!   `current_password` is not needed there, and is ignored if sent (never verified, never
//!   stored). A user the caller may not read is answered as a missing one.
//!
//! Where each step runs: before any transaction, the idempotency key, the body, the new
//! password's policy, and (only when `current_password` is absent) whether the named user is the
//! caller, on a pooled connection of its own, so that the 422 comes before any hashing; then the
//! new password is hashed (argon2id). In the write's transaction: whether the named user is the
//! caller (again, authoritatively) or the caller has Write on them, the current password's
//! verification (on a blocking thread while the transaction is open), and the write.
//!
//! Neither password enters the idempotency hash (method and path only: it is a fast, unsalted
//! SHA-256 the application role can read back, so a password in it could be found by guessing),
//! the stored response (the empty `204`), the audit log (a password changes no field of the User
//! record, so no row is written, `super::stored`) or a log line. A retry with the same key
//! replays the first answer whatever passwords it carries (a client makes a new key for a new
//! password).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::response::Response;
use erpcraft_api::{ErrorDetail, PasswordRequest};
use erpcraft_auth::password::Password;
use erpcraft_auth::user::PreparedPassword;
use erpcraft_auth::{AuthError, Principal};
use erpcraft_records::RecordError;
use sqlx::{Postgres, Transaction};

use super::access::{SelfAllowed, find_for_write, is_self};
use super::context::{UserContext, user_name};
use super::write::{Change, Plan, from_auth, no_content, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, Reply, request_hash};
use crate::respond::ServerError;

/// The text of a body that is not the JSON this route takes.
const NOT_A_PASSWORD: &str =
    "The body must be a JSON object with password, and current_password for your own.";

/// The body field that holds the current password.
const CURRENT_PASSWORD_FIELD: &str = "current_password";

/// What a 422 for a missing current password says of the field.
const CURRENT_PASSWORD_REQUIRED: &str = "is required to change your own password";

/// A password set, checked and ready to run.
pub(crate) struct PasswordPlan {
    /// The user's name, as the path gives it.
    name: String,
    /// The new password, checked and hashed.
    password: PreparedPassword,
    /// The current password as typed, if given; shared so a retried transaction verifies again.
    current: Option<Arc<Password>>,
}

/// `PUT` on a user's password.
pub(crate) async fn put_password(
    State(state): State<AppState>,
    context: UserContext,
    name: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let plan = prepare(&state, &context, (name, body)).await;
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction, then hashes the new password.
async fn prepare(
    state: &AppState,
    context: &UserContext,
    (name, body): (Result<Path<String>, PathRejection>, Result<Bytes, BytesRejection>),
) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let name = user_name(name)?;
    let bytes = body.map_err(ServerError::BodyRejected)?;
    let PasswordRequest { password, current_password } = serde_json::from_slice(&bytes)
        .map_err(|source| ServerError::malformed(NOT_A_PASSWORD, source))?;
    let new = Password::new(password);
    new.check_policy().map_err(|violation| from_auth(state, AuthError::WeakPassword(violation)))?;
    let current = current_password.map(|typed| Arc::new(Password::new(typed)));
    if current.is_none() && names_the_caller(state, context, &name).await? {
        return Err(current_password_required());
    }
    let password =
        state.auth().prepare_password(new).await.map_err(|error| from_auth(state, error))?;
    let hash = request_hash(context.method.as_str(), &context.path, &[]);
    let change = Change::Password(PasswordPlan { name, password, current });
    Ok(Plan { key, hash, change })
}

/// `true` when `name` is the caller's own user, asked on a pooled connection of its own, before
/// the write's transaction (which asks again).
async fn names_the_caller(
    state: &AppState,
    context: &UserContext,
    name: &str,
) -> Result<bool, ServerError> {
    let mut conn = state.pool().acquire().await.map_err(ServerError::Database)?;
    is_self(&mut conn, (context.principal, name)).await
}

/// Sets the password of `plan`'s user, as `principal`, in the write's transaction: their own
/// once the current password is verified, someone else's with Write on them.
pub(crate) async fn set_password(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, plan): (Principal, &PasswordPlan),
) -> Result<Reply, ServerError> {
    let named = (principal, plan.name.as_str(), SelfAllowed::Yes);
    let target = find_for_write(state, tx, named).await?;
    let tenant = principal.tenant_id;
    let auth = state.auth();
    if target.is_self {
        let current = plan.current.as_ref().ok_or_else(current_password_required)?;
        let verified =
            auth.verify_current_password_on(tx, (tenant, target.id), Arc::clone(current)).await;
        verified.map_err(|error| from_auth(state, error))?;
    }
    let set = auth.set_password_on(tx, (tenant, target.id), &plan.password).await;
    set.map_err(|error| from_auth(state, error))?;
    Ok(no_content())
}

/// The 422 for users changing their own password without giving the current one.
fn current_password_required() -> ServerError {
    let detail = ErrorDetail {
        field: CURRENT_PASSWORD_FIELD.to_owned(),
        issue: CURRENT_PASSWORD_REQUIRED.to_owned(),
    };
    ServerError::Records(RecordError::Invalid(vec![detail]))
}
