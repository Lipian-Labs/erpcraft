// SPDX-License-Identifier: AGPL-3.0-only
//! `user create`: a user of a tenant, with a password and roles, in one transaction.
//!
//! - Everything that can be refused without the password is checked first (the email's shape,
//!   the privileges, the migrations, the tenant and the roles), so nobody types a password for a
//!   command that was going to fail.
//! - The password goes through erpcraft-auth's `prepare_password`, the policy and the argon2id
//!   hashing the server uses, before the transaction starts: no lock is held while argon2 runs.
//! - One transaction, acting as `erpcraft_owner`, looks the tenant and roles up again (the
//!   role rows locked `FOR SHARE`, so none is disabled or removed before the commit), creates
//!   the user (`create_user_on`), stores the hash and revokes any session (`set_password_on`,
//!   through `user_set_password_hash`) and gives the roles. It commits all of it or nothing: a
//!   refused email, an unknown role or a failure leaves no user behind.

use std::sync::Arc;

use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::user::{Email, NewUser, PreparedPassword, UserType};
use erpcraft_auth::{AuthError, AuthService, UserId};
use sqlx::postgres::PgPool;

use super::roles::{Targets, find_targets, grant_roles};
use crate::cli::NewAdminUser;
use crate::error::AdminError;
use crate::owner::{begin_as_owner, check_set_up};
use crate::password::{Terminal, read_new_password};

/// A user made by `user create`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedUser {
    /// Their id.
    pub id: i64,
    /// Their email as stored (trimmed and lower-cased).
    pub email: String,
    /// Their tenant's id.
    pub tenant_id: i64,
}

/// Creates the user `new` asks for, with the password read from `terminal`.
///
/// # Errors
/// [`AdminError::Auth`] (a refused email, full name or password), [`AdminError::UserExists`]
/// (nothing changed), [`AdminError::UnknownTenant`], [`AdminError::UnknownRole`],
/// [`AdminError::RoleDisabled`], [`AdminError::Password`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn create_user(
    pool: &PgPool,
    new: &NewAdminUser,
    terminal: &mut dyn Terminal,
) -> Result<CreatedUser, AdminError> {
    let email =
        Email::parse(&new.email).map_err(|e| AdminError::Auth(AuthError::InvalidUser(e)))?;
    check_set_up(pool).await?;
    let mut lookup = begin_as_owner(pool).await?;
    find_targets(&mut lookup, new).await?;
    lookup.rollback().await.map_err(AdminError::database("rolling back"))?;

    let password = read_new_password(terminal)?;
    let auth = AuthService::new(pool.clone(), Arc::new(SystemClock)).map_err(AdminError::Auth)?;
    let prepared = auth.prepare_password(password).await.map_err(AdminError::Auth)?;
    let request = Request { new, email: &email, prepared: &prepared };
    let (targets, user) = write_user(pool, &auth, request).await?;
    Ok(CreatedUser { id: user.0, email: email.as_str().to_owned(), tenant_id: targets.tenant.0 })
}

/// What the transaction writes.
struct Request<'input> {
    new: &'input NewAdminUser,
    email: &'input Email,
    prepared: &'input PreparedPassword,
}

/// The one transaction that makes the user, sets the password and gives the roles.
async fn write_user(
    pool: &PgPool,
    auth: &AuthService,
    Request { new, email, prepared }: Request<'_>,
) -> Result<(Targets, UserId), AdminError> {
    let mut tx = begin_as_owner(pool).await?;
    let targets = find_targets(&mut tx, new).await?;
    let profile = NewUser {
        email: email.as_str(),
        full_name: &new.full_name,
        language: None,
        time_zone: None,
        user_type: UserType::Staff,
    };
    let created = auth.create_user_on(&mut tx, (targets.tenant, &profile)).await;
    let user = created.map_err(|error| refused_user(error, email))?;
    auth.set_password_on(&mut tx, (targets.tenant, user), prepared)
        .await
        .map_err(AdminError::Auth)?;
    grant_roles(&mut tx, (targets.tenant, user), &targets.roles).await?;
    tx.commit().await.map_err(AdminError::database("committing the user"))?;
    Ok((targets, user))
}

/// A refusal of `create_user_on`: a taken email is a duplicate, anything else erpcraft-auth's.
fn refused_user(error: AuthError, email: &Email) -> AdminError {
    match error {
        AuthError::EmailTaken => AdminError::UserExists(email.as_str().to_owned()),
        other => AdminError::Auth(other),
    }
}
