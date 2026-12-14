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
//!   through `user_set_password_hash`), gives the roles and writes the audit row and the
//!   security event of the password (`super::audit`). It commits all of it or nothing: a
//!   refused email, an unknown role or a failure leaves no user behind, and no user is made
//!   without the rows that say who made them.

use std::sync::Arc;

use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::user::{Email, NewUser, PreparedPassword, UserType};
use erpcraft_auth::{AuthError, AuthService};

use super::audit::{CreatedRecord, audit_created, audit_password_set};
use super::find::{UserAccount, parse_email};
use super::roles::{find_targets, grant_roles};
use crate::cli::NewAdminUser;
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};
use crate::password::{Terminal, read_new_password};

/// The kind of user the program makes: staff, who work in the desktop app.
const USER_TYPE: UserType = UserType::Staff;

/// Creates the user `new` asks for, with the password read from `terminal`.
///
/// # Errors
/// [`AdminError::Auth`] (a refused email, full name or password), [`AdminError::UserExists`]
/// (nothing changed), [`AdminError::UnknownTenant`], [`AdminError::UnknownRole`],
/// [`AdminError::RoleDisabled`], [`AdminError::Password`], [`AdminError::Audit`], what the
/// set-up check refuses, or [`AdminError::Database`].
pub async fn create_user(
    admin: &Admin,
    new: &NewAdminUser,
    terminal: &mut dyn Terminal,
) -> Result<UserAccount, AdminError> {
    let email = parse_email(&new.email)?;
    check_set_up(&admin.pool).await?;
    let mut lookup = begin_as_owner(&admin.pool).await?;
    find_targets(&mut lookup, new).await?;
    lookup.rollback().await.map_err(AdminError::database("rolling back"))?;

    let password = read_new_password(terminal)?;
    let clock = Arc::new(SystemClock);
    let auth = AuthService::new(admin.pool.clone(), clock).map_err(AdminError::Auth)?;
    let prepared = auth.prepare_password(password).await.map_err(AdminError::Auth)?;
    let request = Request { new, email: &email, prepared: &prepared };
    write_user(admin, &auth, request).await
}

/// What the transaction writes.
struct Request<'input> {
    new: &'input NewAdminUser,
    email: &'input Email,
    prepared: &'input PreparedPassword,
}

/// The one transaction that makes the user, sets the password, gives the roles and writes the
/// audit rows.
async fn write_user(
    admin: &Admin,
    auth: &AuthService,
    Request { new, email, prepared }: Request<'_>,
) -> Result<UserAccount, AdminError> {
    let mut tx = begin_as_owner(&admin.pool).await?;
    let targets = find_targets(&mut tx, new).await?;
    let tenant = targets.tenant;
    // Trimmed here as erpcraft-auth stores it, so the audit row is worked out from what is stored.
    let full_name = new.full_name.trim();
    let profile = NewUser {
        email: email.as_str(),
        full_name,
        language: None,
        time_zone: None,
        user_type: USER_TYPE,
    };
    let created = auth.create_user_on(&mut tx, (tenant, &profile)).await;
    let user = created.map_err(|error| refused_user(error, email))?;
    auth.set_password_on(&mut tx, (tenant, user), prepared).await.map_err(AdminError::Auth)?;
    grant_roles(&mut tx, (tenant, user), &targets.roles).await?;
    let record = CreatedRecord {
        tenant,
        user,
        email: email.as_str(),
        full_name,
        user_type: USER_TYPE,
        roles: &new.roles,
    };
    audit_created(&mut tx, &admin.operator, &record).await?;
    audit_password_set(&mut tx, &admin.operator, (tenant, user)).await?;
    tx.commit().await.map_err(AdminError::database("committing the user"))?;
    Ok(UserAccount { id: user.0, email: email.as_str().to_owned(), tenant_id: tenant.0 })
}

/// A refusal of `create_user_on`: a taken email is a duplicate, anything else erpcraft-auth's.
fn refused_user(error: AuthError, email: &Email) -> AdminError {
    match error {
        AuthError::EmailTaken => AdminError::UserExists(email.as_str().to_owned()),
        other => AdminError::Auth(other),
    }
}
