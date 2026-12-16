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
//!   credentials"). It is checked by erpcraft-auth's `check_current_password` before the write's
//!   transaction, in a short transaction of its own shaped as a sign-in: the email's advisory
//!   lock, then the limits (an address over its rate limit or an account locked by failures is
//!   refused as a sign-in from there would be: 429 with `Retry-After`), then argon2. Every
//!   refusal (a limit, a wrong password) comes back as a pending refusal, its transaction and
//!   lock still open; the route decides on it (see replays below) and in the end records it, a
//!   limit as a refused attempt and a wrong password as a failed one, with the client address
//!   the gates know, committed before the answer. So guessing here
//!   counts towards the same lockout and address limit as at the sign-in form, under the same
//!   lock; the write rate limit bounds it too. A right password records nothing, so a change
//!   never clears the account's failures (only a successful sign-in does), and yields a proof
//!   (the hash it was verified against). The write's transaction then calls
//!   `ensure_password_unchanged_on`, which locks the user's row and refuses unless the stored
//!   hash is still that one, without hashing again: a reset that committed in between is
//!   caught, and one that comes later waits for the write.
//! - **Replays are not checked again, and a duplicate is not counted as a guess.** A retry of a
//!   change that committed carries the old current password, now wrong; checking it would
//!   refuse the retry and count a failure. So before the check, a read-only look at the key
//!   (`idempotency::is_answered`) skips the check when the key has a live stored response to
//!   this same request (the same request hash), and the write's claim, still the authority,
//!   replays it. A key that answered a different request does not skip it: the check runs
//!   (and counts a wrong password), and the claim then refuses the key as reused.
//!   - A duplicate sent while the first request is still running finds no stored response and
//!     is checked. If the first has not committed when the hash is read, the hash is the old
//!     one, the check passes, and the claim waits for the first and replays it (or runs, if it
//!     rolled back). If the first committed before the hash was read, the check fails; the
//!     route then looks at the key again, after the hash was read and with the email's lock
//!     still held, on the pending refusal's own connection (its transaction is `READ
//!     COMMITTED`; a pool of one connection is enough), and since the first's change and its
//!     stored response commit together, that second look sees the response: the refusal is
//!     withdrawn (nothing recorded) and the claim replays. Only when the second look still
//!     finds nothing is the failure recorded and 401 answered.
//!   - A refusal by a limit gets the same second look, so a duplicate whose first request
//!     committed before that look is replayed, not turned away. A limit does not depend on the
//!     first's commit, so if the first commits only after the look, the duplicate is refused
//!     (recorded, 429) as any request from there would be at that moment; its retry finds the
//!     stored response at the first look and is replayed.
//!   - An expired key is checked, as the claim takes it as new. If the key expires between the
//!     look and the claim, the claim runs the write with no proof, which is refused as a wrong
//!     current password without recording a failure (it carries the old password of a change
//!     that committed).
//! - **Someone else's password** needs Write on that user's record (an administrator's reset);
//!   `current_password` is not needed there, and is ignored if sent (never verified, never
//!   stored). A user the caller may not read is answered as a missing one.
//!
//! Where each step runs: before any transaction, the idempotency key, the body, the new
//! password's policy, and whether the named user is the caller, on a pooled connection of its
//! own, so that the 422 comes before any hashing; then, for users changing their own, the look at
//! the key and the current password's check (its own transaction); then the new password is
//! hashed (argon2id). In the write's transaction: whether the named user is the caller (again,
//! authoritatively) or the caller has Write on them, the proof tied to the stored hash, the
//! write, and the security event.
//!
//! Every password set leaves one row in `security_events` (erpcraft-audit's
//! `record_security_event`), written in the write's transaction so it commits or rolls back with
//! the password: the tenant, whose password, who set it, the time, and whether it was the user's
//! own change or an administrator's reset. A replay writes nothing again.
//!
//! Neither password enters the idempotency hash (method and path only: it is a fast, unsalted
//! SHA-256 the application role can read back, so a password in it could be found by guessing),
//! the stored response (the empty `204`), the audit log (a password changes no field of the User
//! record, so no row is written, `super::stored`), the security event (which holds no password,
//! hash or length) or a log line. A retry with the same key
//! replays the first answer whatever passwords it carries (a client makes a new key for a new
//! password).

use std::net::IpAddr;

use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::response::Response;
use erpcraft_api::{ErrorDetail, PasswordRequest};
use erpcraft_audit::{SecurityEvent, record_security_event};
use erpcraft_auth::password::Password;
use erpcraft_auth::user::PreparedPassword;
use erpcraft_auth::{
    AuthError, CredentialRefusal, CurrentPassword, PasswordCheck, PendingRefusal, Principal,
    TenantId, VerifiedPassword,
};
use erpcraft_records::RecordError;
use sqlx::{Postgres, Transaction};

use super::access::{SelfAllowed, find_for_write, is_self};
use super::context::{UserContext, user_name};
use super::write::{Change, Plan, from_auth, no_content, respond};
use crate::app::AppState;
use crate::db::begin_read_only;
use crate::edge::ClientAddress;
use crate::idempotency::{Claim, IdempotencyKey, Reply, is_answered, request_hash};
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
    /// For users changing their own password: the proof that the current one was checked, or
    /// `None` when it was not (someone else's password, or a replay the claim answers).
    proof: Option<VerifiedPassword>,
    /// Whether the body gave `current_password`.
    current_given: bool,
}

/// What a password request carries besides its context.
type PasswordParts = (Result<Path<String>, PathRejection>, Result<Bytes, BytesRejection>, IpAddr);

/// `PUT` on a user's password.
pub(crate) async fn put_password(
    State(state): State<AppState>,
    context: UserContext,
    ClientAddress(client): ClientAddress,
    name: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let plan = prepare(&state, &context, (name, body, client)).await;
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction, the current password among it, then
/// hashes the new password.
async fn prepare(
    state: &AppState,
    context: &UserContext,
    (name, body, client): PasswordParts,
) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let name = user_name(name)?;
    let bytes = body.map_err(ServerError::BodyRejected)?;
    let PasswordRequest { password, current_password } = serde_json::from_slice(&bytes)
        .map_err(|source| ServerError::malformed(NOT_A_PASSWORD, source))?;
    let new = Password::new(password);
    new.check_policy().map_err(|violation| from_auth(state, AuthError::WeakPassword(violation)))?;
    let current_given = current_password.is_some();
    let hash = request_hash(context.method.as_str(), &context.path, &[]);
    let proof = if names_the_caller(state, context, &name).await? {
        let typed = current_password.ok_or_else(current_password_required)?;
        let request = Claim { principal: context.principal, key: &key, hash };
        check_current(state, &request, (Password::new(typed), client)).await?
    } else {
        None
    };
    let password =
        state.auth().prepare_password(new).await.map_err(|error| from_auth(state, error))?;
    let change = Change::Password(PasswordPlan { name, password, proof, current_given });
    Ok(Plan { key, hash, change })
}

/// The caller's current password checked by erpcraft-auth (its own transaction), unless the
/// key already has a stored response to this request: then `None`, and the write's claim
/// replays it.
async fn check_current(
    state: &AppState,
    request: &Claim<'_>,
    (password, client_address): (Password, IpAddr),
) -> Result<Option<VerifiedPassword>, ServerError> {
    if is_answered_now(state, request).await? {
        return Ok(None);
    }
    let check = CurrentPassword { principal: request.principal, password, client_address };
    let found = state.auth().check_current_password(check).await;
    match found.map_err(|error| from_auth(state, error))? {
        PasswordCheck::Verified(proof) => Ok(Some(proof)),
        PasswordCheck::Refused(pending) => settle_refusal(state, request, pending).await,
    }
}

/// Decides on a refusal of the check (a wrong current password, or a limit reached), the
/// email's lock still held: looks at the key again, on the refusal's own connection (so a pool
/// of one connection is enough), now that the hash was read. If a duplicate of this request
/// committed meanwhile (its change and its stored response become visible together, so a hash
/// it replaced is seen with the response), the refusal is withdrawn, nothing is recorded, and
/// `None` lets the claim replay. Otherwise the attempt is recorded as the check recorded it
/// (`failed`, or `refused` for a limit) and the refusal is the answer: 401, or 429 with its
/// `Retry-After`. If the look fails, the refusal is dropped (rolled back, nothing recorded) and
/// the database error answered.
async fn settle_refusal(
    state: &AppState,
    request: &Claim<'_>,
    mut pending: PendingRefusal,
) -> Result<Option<VerifiedPassword>, ServerError> {
    if is_answered(pending.connection(), request).await? {
        pending.withdraw().await.map_err(|error| from_auth(state, error))?;
        return Ok(None);
    }
    Err(from_auth(state, pending.record().await))
}

/// Whether `request`'s key has a stored response to it, looked at in a read-only transaction of
/// its own for the caller's tenant, before the check.
async fn is_answered_now(state: &AppState, request: &Claim<'_>) -> Result<bool, ServerError> {
    let tenant = request.principal.tenant_id;
    let mut tx = begin_read_only(state.pool(), tenant).await.map_err(ServerError::Database)?;
    let answered = is_answered(&mut *tx, request).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok(answered)
}

/// `true` when `name` is the caller's own user, asked in a read-only transaction of its own for
/// the caller's tenant, before the write's transaction (which asks again, authoritatively).
async fn names_the_caller(
    state: &AppState,
    context: &UserContext,
    name: &str,
) -> Result<bool, ServerError> {
    let tenant = context.principal.tenant_id;
    let mut tx = begin_read_only(state.pool(), tenant).await.map_err(ServerError::Database)?;
    let is_caller = is_self(&mut tx, (context.principal, name)).await?;
    tx.commit().await.map_err(ServerError::Database)?;
    Ok(is_caller)
}

/// Sets the password of `plan`'s user, as `principal`, in the write's transaction: their own
/// once the proof of the current password still holds, someone else's with Write on them; then
/// records the security event in the same transaction.
pub(crate) async fn set_password(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, plan): (Principal, &PasswordPlan),
) -> Result<Reply, ServerError> {
    let named = (principal, plan.name.as_str(), SelfAllowed::Yes);
    let target = find_for_write(state, tx, named).await?;
    let tenant = principal.tenant_id;
    let auth = state.auth();
    let event = if target.is_self {
        let proof = plan.proof.as_ref().ok_or_else(|| unproven(state, plan.current_given))?;
        let still = auth.ensure_password_unchanged_on(tx, (tenant, target.id), proof).await;
        still.map_err(|error| from_auth(state, error))?;
        SecurityEvent::PasswordChanged { user: target.id }
    } else {
        SecurityEvent::PasswordReset { user: target.id, by: principal.user_id }
    };
    let set = auth.set_password_on(tx, (tenant, target.id), &plan.password).await;
    set.map_err(|error| from_auth(state, error))?;
    record_password_event(tx, tenant, event).await?;
    Ok(no_content())
}

/// Writes the security event of a password set (`event`, of `tenant`) in the write's
/// transaction, after the password: it commits or rolls back with it.
pub(crate) async fn record_password_event(
    tx: &mut Transaction<'_, Postgres>,
    tenant: TenantId,
    event: SecurityEvent,
) -> Result<(), ServerError> {
    record_security_event(tx, tenant, event)
        .await
        .map_err(|error| ServerError::Records(RecordError::Audit(error)))
}

/// The refusal of users changing their own password with no proof in the write's transaction:
/// 422 when they gave no current password, else a wrong current password (the check was skipped
/// for a replay whose key then expired, or the name only now turned out to be the caller's), not
/// recorded as a failure.
fn unproven(state: &AppState, current_given: bool) -> ServerError {
    if current_given {
        from_auth(state, AuthError::InvalidCredentials(CredentialRefusal::WrongPassword))
    } else {
        current_password_required()
    }
}

/// The 422 for users changing their own password without giving the current one.
fn current_password_required() -> ServerError {
    let detail = ErrorDetail {
        field: CURRENT_PASSWORD_FIELD.to_owned(),
        issue: CURRENT_PASSWORD_REQUIRED.to_owned(),
    };
    ServerError::Records(RecordError::Invalid(vec![detail]))
}
