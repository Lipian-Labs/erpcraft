// SPDX-License-Identifier: AGPL-3.0-only
//! Turning two-factor sign-in on: [`AuthService::begin_two_factor`] and
//! [`AuthService::confirm_two_factor`].
//!
//! 1. Beginning needs the password the user signs in with (`proof.rs`), so somebody holding only a
//!    stolen access token can't set up a factor that locks the user out. ERPCraft's own is checked
//!    first through [`AuthService::check_current_password`], with the limits and the record of the
//!    sign-in form, so it can't be guessed here without end either. A directory's is checked by
//!    the directory before this is called ([`AuthService::finish_directory_check`]), and its proof
//!    handed in. Then, in one transaction, the caller's session is looked at again under the
//!    user's row lock, the proof needed now is looked at again, and a new random salt is stored,
//!    replacing a set-up never confirmed. The secret is derived from it and shown once; it is
//!    never stored.
//! 2. Confirming takes a code from the app for that set-up (one step either side), under the same
//!    lock, then confirms it with that step taken, makes ten recovery codes, ends the user's other
//!    sessions (the one that did it stays) and writes `two_factor_enabled`, all in one transaction.
//!    A wrong code here is recorded as nothing: the factor is not on yet, and whoever holds the
//!    session could simply begin again.

use std::net::IpAddr;

use zeroize::Zeroizing;

use super::base32;
use super::caller::{lock_caller, user_email};
use super::check::{FactorRefusal, app_code_step};
use super::key::SALT_BYTES;
use super::proof::SetupProof;
use super::recovery::{RecoveryCodes, generate};
use super::store::{FactorEvent, confirm, insert_setup, read_factor, replace_codes, write_event};
use super::types::{BeginTwoFactor, TwoFactorSetup, UseTwoFactor};
use crate::error::AuthError;
use crate::ids::Principal;
use crate::password::Password;
use crate::service::AuthService;
use crate::session::revoke_other_sessions;
use crate::sign_in::{CurrentPassword, PasswordCheck, VerifiedPassword};

impl AuthService {
    /// Begins setting up two-factor sign-in for the signed-in user (see the module
    /// documentation): the secret and the `otpauth` URI for their app, shown once.
    ///
    /// # Errors
    /// [`AuthError::CurrentPasswordRequired`] when the user has a password and none was sent;
    /// [`AuthError::DirectoryPasswordRequired`] when they sign in through the directory and no
    /// proof of the account they are linked to came with it;
    /// what a wrong current password or a limit gets ([`AuthError::InvalidCredentials`],
    /// [`AuthError::AccountLocked`], [`AuthError::RateLimited`], recorded as at sign-in);
    /// [`AuthError::TokenRefused`] when the access token no longer speaks for the user;
    /// [`AuthError::TwoFactorAlreadyOn`]; [`AuthError::NotFound`], [`AuthError::Database`],
    /// [`AuthError::Hashing`], [`AuthError::Task`], [`AuthError::Random`].
    pub async fn begin_two_factor(
        &self,
        request: BeginTwoFactor<'_>,
    ) -> Result<TwoFactorSetup, AuthError> {
        let BeginTwoFactor { principal, access_token, current_password, key, .. } = request;
        let address = request.client_address;
        let password = self.password_for_setup(principal, current_password, address).await?;
        let mut tx = self.begin(principal.tenant_id).await?;
        let now = self.now();
        lock_caller(&mut tx, (principal, access_token), now).await?;
        let proofs = (password.as_ref(), request.directory_account.as_ref());
        self.ensure_proven_on(&mut tx, principal, proofs).await?;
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

    /// The proof of `principal`'s ERPCraft password when that is the one needed; `None` otherwise. A
    /// refusal is recorded as at sign-in.
    async fn password_for_setup(
        &self,
        principal: Principal,
        password: Option<Password>,
        client_address: IpAddr,
    ) -> Result<Option<VerifiedPassword>, AuthError> {
        if self.two_factor_setup_proof(principal).await? != SetupProof::Password {
            return Ok(None);
        }
        let password = password.ok_or(AuthError::CurrentPasswordRequired)?;
        let check = CurrentPassword { principal, password, client_address };
        match self.check_current_password(check).await? {
            PasswordCheck::Verified(proof) => Ok(Some(proof)),
            PasswordCheck::Refused(pending) => Err(pending.record().await),
        }
    }
}
