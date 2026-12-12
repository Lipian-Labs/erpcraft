// SPDX-License-Identifier: AGPL-3.0-only
//! `PUT /api/v1/users/{name}/password`: sets a user's password through erpcraft-auth's
//! `set_password_on`, which refuses a password outside the policy (12 to 128 characters, 422
//! naming `password`) and revokes every session the user has: their access and refresh tokens
//! stop working at once (their API keys do not, as erpcraft-auth keeps them), so a password
//! change signs them out everywhere, the caller's own sessions included when they set their own.
//! Allowed for the user themself, and for a caller with Write on that user's record; a user the
//! caller may not read is answered as a missing one. Answers `204 No Content`.
//!
//! The password is checked and hashed (argon2id) before the transaction. The idempotency hash
//! covers the method and the path only, never the body: it is a fast, unsalted SHA-256 the
//! application role can read back, so a password in it could be found by guessing. The stored
//! response is the empty `204`. So nothing of the password is stored but erpcraft-auth's argon2id
//! hash; and a retry with the same key replays the first answer whatever password it carries
//! (a client makes a new key for a new password). The change of a password changes no field of
//! the User record, so it leaves no audit row (`super::stored`).

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::response::Response;
use erpcraft_api::PasswordRequest;
use erpcraft_auth::Principal;
use erpcraft_auth::password::Password;
use erpcraft_auth::user::PreparedPassword;
use sqlx::PgConnection;

use super::access::{SelfAllowed, find_for_write};
use super::context::{UserContext, user_name};
use super::write::{Change, Plan, from_auth, no_content, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, Reply, request_hash};
use crate::respond::ServerError;

/// The text of a body that is not the JSON this route takes.
const NOT_A_PASSWORD: &str = "The body must be a JSON object with password alone.";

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

/// Checks what can be checked before any transaction, and hashes the password.
async fn prepare(
    state: &AppState,
    context: &UserContext,
    (name, body): (Result<Path<String>, PathRejection>, Result<Bytes, BytesRejection>),
) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let name = user_name(name)?;
    let bytes = body.map_err(ServerError::BodyRejected)?;
    let PasswordRequest { password } = serde_json::from_slice(&bytes)
        .map_err(|source| ServerError::malformed(NOT_A_PASSWORD, source))?;
    let password = state
        .auth()
        .prepare_password(Password::new(password))
        .await
        .map_err(|error| from_auth(state, error))?;
    let hash = request_hash(context.method.as_str(), &context.path, &[]);
    Ok(Plan { key, hash, change: Change::Password { name, password } })
}

/// Sets the password of the user named `name`, as `principal`, on the write's connection.
pub(crate) async fn set_password(
    state: &AppState,
    conn: &mut PgConnection,
    (principal, name, password): (Principal, &str, &PreparedPassword),
) -> Result<Reply, ServerError> {
    let target = find_for_write(state, conn, (principal, name, SelfAllowed::Yes)).await?;
    let tenant = principal.tenant_id;
    let set = state.auth().set_password_on(conn, (tenant, target.id), password).await;
    set.map_err(|error| from_auth(state, error))?;
    Ok(no_content())
}
