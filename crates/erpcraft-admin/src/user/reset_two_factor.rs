// SPDX-License-Identifier: AGPL-3.0-only
//! `user reset-two-factor`: turns a user's two-factor sign-in off, for one who lost both their
//! authenticator and their recovery codes, or after the servers' two-factor key was lost.
//!
//! - One transaction, acting as `erpcraft_owner`, finds the user (their row locked), removes their
//!   factor and recovery codes and ends every open session they have (erpcraft-auth's
//!   `reset_two_factor_on`), and writes a `two_factor_reset` security event naming the program and
//!   the operating-system account that ran it: all of it commits, or nothing does.
//! - A user whose factor is not on is left alone: nothing is written (a set-up begun and never
//!   confirmed stays too), no event either, and the result says so.
//! - There is no route in the server for this: whoever may write users there may set passwords
//!   already, and both together would undo the second factor. Somebody with the database owner's
//!   login on the server's machine can do anything anyway.

use std::sync::Arc;

use erpcraft_audit::Operator;
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::{AuthService, Principal, TenantId, UserId};
use sqlx::PgConnection;

use super::find::{find_user, parse_email};
use super::switch::Switched;
use crate::cli::UserRef;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};

/// The security event of an operator's reset, with the program and the account that ran it.
const INSERT_RESET_EVENT: &str = "INSERT INTO security_events \
     (tenant_id, event, user_id, system_actor, os_user) \
     VALUES ($1, 'two_factor_reset', $2, $3, $4)";

/// Turns off two-factor sign-in for the user `named` names and ends their open sessions.
///
/// # Errors
/// [`AdminError::Auth`] (an email that is not one), [`AdminError::UnknownTenant`],
/// [`AdminError::UnknownUser`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn reset_two_factor(admin: &Admin, named: &UserRef) -> Result<Switched, AdminError> {
    let email = parse_email(&named.email)?;
    check_set_up(&admin.pool).await?;
    let clock = Arc::new(SystemClock);
    let auth = AuthService::new(admin.pool.clone(), clock).map_err(AdminError::Auth)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (named, &email)).await?;
    let user = found.account(&email);
    let principal = Principal { tenant_id: found.tenant, user_id: found.user };
    let was_on = auth.reset_two_factor_on(&mut tx, principal).await.map_err(AdminError::Auth)?;
    if !was_on {
        tx.rollback().await.map_err(AdminError::database("rolling back"))?;
        return Ok(Switched { user, changed: false });
    }
    record_reset(&mut tx, &admin.operator, (found.tenant, found.user)).await?;
    tx.commit().await.map_err(AdminError::database("committing the reset"))?;
    Ok(Switched { user, changed: true })
}

/// Writes the security event of `operator` resetting the two-factor sign-in of `user` of
/// `tenant`, on `conn`.
async fn record_reset(
    conn: &mut PgConnection,
    operator: &Operator,
    (tenant, user): (TenantId, UserId),
) -> Result<(), AdminError> {
    sqlx::query(INSERT_RESET_EVENT)
        .bind(tenant.0)
        .bind(user.0)
        .bind(operator.program())
        .bind(operator.os_user())
        .execute(conn)
        .await
        .map_err(AdminError::database("recording the reset"))?;
    Ok(())
}
