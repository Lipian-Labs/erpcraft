// SPDX-License-Identifier: AGPL-3.0-only
//! Turning two-factor sign-in on: [`AuthService::begin_two_factor`] and
//! [`AuthService::confirm_two_factor`].
//!
//! 1. Beginning checks the current password first, when the user has one, through
//!    [`AuthService::check_current_password`]: the same limits and the same record as at the
//!    sign-in form, so somebody holding only a stolen access token can neither set up a factor that
//!    locks the user out nor guess the password here without end. A user who signs in only through
//!    the directory has no password and needs none, nor does one whose tenant no longer takes
//!    their password. Then, in one transaction, the caller's session is looked at again under the
//!    user's row lock, the password is tied to the check
//!    ([`AuthService::ensure_password_unchanged_on`]), and a new random salt is stored, replacing
//!    a set-up never confirmed. The secret is derived from it and shown once; it is never stored.
//! 2. Confirming takes a code from the app for that set-up (one step either side), under the same
//!    lock, then confirms it with that step taken, makes ten recovery codes, ends the user's other
//!    sessions (the one that did it stays) and writes `two_factor_enabled`, all in one transaction.
//!    A wrong code here is recorded as nothing: the factor is not on yet, and whoever holds the
//!    session could simply begin again.

use std::net::IpAddr;

use sqlx::PgConnection;
use zeroize::Zeroizing;

use super::base32;
use super::caller::{lock_caller, user_email};
use super::check::{FactorRefusal, app_code_step};
use super::key::SALT_BYTES;
use super::recovery::{RecoveryCodes, generate};
use super::store::{FactorEvent, confirm, insert_setup, read_factor, replace_codes, write_event};
use super::types::{BeginTwoFactor, TwoFactorSetup, UseTwoFactor};
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::Principal;
use crate::password::Password;
use crate::service::AuthService;
use crate::session::revoke_other_sessions;
use crate::sign_in::{CurrentPassword, PasswordCheck, VerifiedPassword};

/// Whether user `$2` of tenant `$1` has a password.
const HAS_PASSWORD: &str =
    "SELECT EXISTS (SELECT FROM user_passwords WHERE tenant_id = $1 AND user_id = $2)";

impl AuthService {
    /// Begins setting up two-factor sign-in for the signed-in user (see the module
    /// documentation): the secret and the `otpauth` URI for their app, shown once.
    ///
    /// # Errors
    /// [`AuthError::CurrentPasswordRequired`] when the user has a password and none was sent;
    /// what a wrong current password or a limit gets ([`AuthError::InvalidCredentials`],
    /// [`AuthError::AccountLocked`], [`AuthError::RateLimited`], recorded as at sign-in);
    /// [`AuthError::TokenRefused`] when the access token no longer speaks for the user;
    /// [`AuthError::TwoFactorAlreadyOn`]; [`AuthError::NotFound`], [`AuthError::Database`],
    /// [`AuthError::Hashing`], [`AuthError::Task`], [`AuthError::Random`].
    pub async fn begin_two_factor(
        &self,
        request: BeginTwoFactor<'_>,
    ) -> Result<TwoFactorSetup, AuthError> {
        let BeginTwoFactor { principal, access_token, current_password, client_address, key } =
            request;
        let proof = self.password_for_setup(principal, current_password, client_address).await?;
        let mut tx = self.begin(principal.tenant_id).await?;
        let now = self.now();
        lock_caller(&mut tx, (principal, access_token), now).await?;
        if let Some(proof) = &proof {
            let whose = (principal.tenant_id, principal.user_id);
            self.ensure_password_unchanged_on(&mut tx, whose, proof).await?;
        }
        if read_factor(&mut tx, principal).await?.is_some_and(|stored| stored.is_confirmed) {
            return Err(AuthError::TwoFactorAlreadyOn);
        }
        let email = user_email(&mut tx, principal).await?;
        let mut salt = [0_u8; SALT_BYTES];
        getrandom::fill(&mut salt).map_err(AuthError::Random)?;
        let secret = key.secret_for(principal, &salt).ok_or(AuthError::SecondFactorUnavailable)?;
        insert_setup(&mut tx, (principal, &salt, &key.id()), now).await?;
        tx.commit().await?;
        let secret_base32 = Zeroizing::new(base32::encode(secret.as_slice()));
        Ok(TwoFactorSetup::new(secret_base32, &email))
    }

    /// Confirms the set-up begun with a code from the app: two-factor sign-in is on from now, the
    /// user's other sessions end, and their ten recovery codes are given, once.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] when the access token no longer speaks for the user;
    /// [`AuthError::TwoFactorNotStarted`], [`AuthError::TwoFactorAlreadyOn`];
    /// [`AuthError::SecondFactorUnavailable`] without the key the set-up was begun under;
    /// [`AuthError::SecondFactorRefused`] for a wrong code; [`AuthError::Database`],
    /// [`AuthError::Random`].
    pub async fn confirm_two_factor(
        &self,
        request: UseTwoFactor<'_>,
    ) -> Result<RecoveryCodes, AuthError> {
        let UseTwoFactor { principal, access_token, code, key, .. } = request;
        let mut tx = self.begin(principal.tenant_id).await?;
        let now = self.now();
        let session = lock_caller(&mut tx, (principal, access_token), now).await?;
        let stored =
            read_factor(&mut tx, principal).await?.ok_or(AuthError::TwoFactorNotStarted)?;
        if stored.is_confirmed {
            return Err(AuthError::TwoFactorAlreadyOn);
        }
        let step = app_code_step((principal, &stored), (code, key), now)
            .map_err(FactorRefusal::into_error)?
            .ok_or(AuthError::SecondFactorRefused)?;
        if !confirm(&mut tx, (principal, step), now).await? {
            return Err(AuthError::TwoFactorNotStarted);
        }
        let (codes, hashes) = generate()?;
        replace_codes(&mut tx, (principal, &hashes), now).await?;
        revoke_other_sessions(&mut tx, (principal, session), now).await?;
        write_event(&mut tx, principal, FactorEvent::Enabled).await?;
        tx.commit().await?;
        Ok(codes)
    }

    /// The proof of `principal`'s current password when they have one; `None` when they have
    /// none, or the tenant no longer takes it (they sign in through its directory or provider,
    /// and the password is not theirs to give any more). A refusal is recorded as at sign-in.
    async fn password_for_setup(
        &self,
        principal: Principal,
        password: Option<Password>,
        client_address: IpAddr,
    ) -> Result<Option<VerifiedPassword>, AuthError> {
        let mut tx = self.begin(principal.tenant_id).await?;
        let has_password = has_password(&mut tx, principal).await?;
        tx.commit().await?;
        if !has_password {
            return Ok(None);
        }
        let password = password.ok_or(AuthError::CurrentPasswordRequired)?;
        let check = CurrentPassword { principal, password, client_address };
        match self.check_current_password(check).await? {
            PasswordCheck::Verified(proof) => Ok(Some(proof)),
            PasswordCheck::Refused(pending)
                if pending.credential_refusal() == Some(CredentialRefusal::PasswordSignInOff) =>
            {
                pending.withdraw().await?;
                Ok(None)
            }
            PasswordCheck::Refused(pending) => Err(pending.record().await),
        }
    }
}

/// Whether `principal` has a password.
async fn has_password(conn: &mut PgConnection, principal: Principal) -> Result<bool, AuthError> {
    let has: bool = sqlx::query_scalar(HAS_PASSWORD)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_one(conn)
        .await?;
    Ok(has)
}
