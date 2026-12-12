// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /api/v1/users/{name}/disable`: disables a user through erpcraft-auth's
//! `disable_user_on`: they can no longer sign in, every session they have is revoked at once
//! (their access and refresh tokens stop working), and their API keys are refused while they
//! stay disabled. Needs Write on that user's record; a user the caller may not read is answered
//! as a missing one. Answers `204 No Content`; disabling a disabled user answers the same. A
//! sign-in in progress is stopped too: it re-checks the user under a lock that conflicts with
//! the disable's update, so it is either refused or its session is revoked here.
//!
//! An action, not a field write: erpcraft-auth offers no general profile update yet, and the
//! server never writes user rows itself, so `PATCH /api/v1/users/{name}` stays refused until it
//! does. The body is ignored, and the idempotency hash covers the method and the path. The audit
//! row records `enabled` going from true to false (none when the user was disabled already).
//!
//! A user with Write on their own record may disable themself. The user is read back for the
//! audit row with no second permission check: the check has passed, and a disabled user has no
//! roles left, so reading back as the caller would refuse the very change just made.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::response::Response;
use erpcraft_auth::Principal;
use sqlx::{Postgres, Transaction};

use super::access::{SelfAllowed, find_for_write};
use super::context::{UserContext, user_name};
use super::stored::{audit_change, load_user};
use super::write::{Change, Plan, from_auth, no_content, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, Reply, request_hash};
use crate::respond::ServerError;

/// `POST` on a user's disable action.
pub(crate) async fn post_disable(
    State(state): State<AppState>,
    context: UserContext,
    name: Result<Path<String>, PathRejection>,
) -> Response {
    let plan = prepare(&context, name);
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction.
fn prepare(
    context: &UserContext,
    name: Result<Path<String>, PathRejection>,
) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let name = user_name(name)?;
    let hash = request_hash(context.method.as_str(), &context.path, &[]);
    Ok(Plan { key, hash, change: Change::Disable { name } })
}

/// Disables the user named `name`, as `principal`, in the write's transaction.
pub(crate) async fn disable_user(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, name): (Principal, &str),
) -> Result<Reply, ServerError> {
    let target = find_for_write(state, tx, (principal, name, SelfAllowed::No)).await?;
    let before = target.before.ok_or(ServerError::Internal("a user to disable was not read"))?;
    let tenant = principal.tenant_id;
    let disabled = state.auth().disable_user_on(tx, (tenant, target.id)).await;
    disabled.map_err(|error| from_auth(state, error))?;
    let after = load_user(state, tx, (principal, target.id)).await?;
    audit_change(state, tx, (principal, &before, &after)).await?;
    Ok(no_content())
}
