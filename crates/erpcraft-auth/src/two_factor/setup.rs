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
//!    replacing a set-up never confirmed, with a new random id (`setup_id`, made by Postgres). The
//!    secret is derived from it and shown once; it is never stored. The id is given with it.
//! 2. Confirming takes a code from the app for that set-up (one step either side) within 15
//!    minutes. A confirm that names a set-up's id is refused, before the code is looked at, when
//!    the pending set-up is not that one (another session of the user began a newer one): the
//!    screen that sent it showed a secret that is no longer the one a code would be checked
//!    against. The id proves nothing by itself; the code is still checked. Then it confirms it
//!    with that step taken, makes ten recovery codes, ends the user's other sessions (the one
//!    that did it stays) and writes `two_factor_enabled`, all in one transaction. A wrong code is
//!    recorded and limited as at sign-in: somebody holding another
//!    session of the user could otherwise guess at a set-up the user left open.

use std::net::IpAddr;
use std::time::Duration;

use zeroize::Zeroizing;

use super::base32;
use super::caller::{lock_caller, user_email};
use super::check::limited_code_step;
use super::key::SALT_BYTES;
use super::manage::OpenStep;
use super::proof::SetupProof;
use super::recovery::{RecoveryCodes, generate};
use super::store::{
    FactorEvent, StoredFactor, confirm, insert_setup, read_factor, replace_codes, write_event,
};
use super::types::{BeginTwoFactor, TwoFactorSetup, UseTwoFactor};
use crate::error::AuthError;
use crate::ids::Principal;
use crate::password::Password;
use crate::service::AuthService;
use crate::session::revoke_other_sessions;
use crate::sign_in::{CurrentPassword, PasswordCheck, VerifiedPassword};

/// How long a set-up can be confirmed. It took the password to begin, and confirming takes only a
/// session and a code, so one left open does not stay a way in.
const SETUP_LIFETIME: Duration = Duration::from_mins(15);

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
        let setup_id = insert_setup(&mut tx, (principal, &salt, &key.id()), now).await?;
        tx.commit().await?;
        let secret_base32 = Zeroizing::new(base32::encode(secret.as_slice()));
        Ok(TwoFactorSetup::new(secret_base32, &email, setup_id))
    }

    /// Confirms the set-up begun with a code from the app: two-factor sign-in is on from now, the
    /// user's other sessions end, and their ten recovery codes are given, once.
    ///
    /// `setup_id` is the id of the set-up the client showed ([`TwoFactorSetup::setup_id`]): when
    /// it is not the pending set-up's (a newer one replaced it, or none is pending), the confirm
    /// is refused before the code is looked at, and nothing is spent or recorded, over a sign-in
    /// limit too. `None`, from a
    /// client that sends none, confirms whatever set-up is pending, as before set-ups had ids.
    ///
    /// # Errors
    /// [`AuthError::TokenRefused`] when the access token no longer speaks for the user;
    /// [`AuthError::TwoFactorSetupReplaced`] for a `setup_id` that is not the pending set-up's;
    /// [`AuthError::TwoFactorNotStarted`], also for a set-up begun more than 15 minutes ago;
    /// [`AuthError::TwoFactorAlreadyOn`]; [`AuthError::AccountLocked`] or
    /// [`AuthError::RateLimited`] when over a limit;
    /// [`AuthError::SecondFactorUnavailable`] without the key the set-up was begun under;
    /// [`AuthError::SecondFactorRefused`] for a wrong code; [`AuthError::Database`],
    /// [`AuthError::Random`].
    pub async fn confirm_two_factor(
        &self,
        request: UseTwoFactor<'_>,
        setup_id: Option<&str>,
    ) -> Result<RecoveryCodes, AuthError> {
        let UseTwoFactor { principal, code, key, .. } = request;
        let mut open = self.open_step(&request, setup_id).await?;
        let stored = read_factor(&mut open.tx, principal).await?;
        ensure_same_setup(stored.as_ref(), setup_id)?;
        let stored = stored.ok_or(AuthError::TwoFactorNotStarted)?;
        if stored.is_confirmed {
            return Err(AuthError::TwoFactorAlreadyOn);
        }
        let ends_at = stored.created_at.checked_add(SETUP_LIFETIME);
        if ends_at.is_none_or(|ends_at| open.now >= ends_at) {
            return Err(AuthError::TwoFactorNotStarted);
        }
        let typed = (code, key);
        let step = limited_code_step(&mut open.tx, (principal, &stored), typed, open.now).await?;
        let step = match step {
            Ok(step) => step,
            Err(refusal) => return Err(open.refuse(refusal).await),
        };
        let OpenStep { mut tx, session, now, .. } = open;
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

/// Refuses a confirm that names `setup_id` when `stored` is not that set-up: none is there, or
/// another one is (begun later, or begun before set-ups had ids). A confirm that names none
/// passes. A confirmed factor with that id passes too, to be refused as already on.
pub(super) fn ensure_same_setup(
    stored: Option<&StoredFactor>,
    setup_id: Option<&str>,
) -> Result<(), AuthError> {
    let Some(named) = setup_id else {
        return Ok(());
    };
    let own = stored.and_then(|stored| stored.setup_id.as_deref());
    if own.is_some_and(|own| own.eq_ignore_ascii_case(named.trim())) {
        Ok(())
    } else {
        Err(AuthError::TwoFactorSetupReplaced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Timestamp;

    const OWN: &str = "5f0c8a2e-3b1d-4c6e-9a7f-2d4b6c8e0a1f";
    const OTHER: &str = "0b6f1c3d-7e2a-4f8b-9c1d-3e5f7a9b1c2d";

    fn stored(setup_id: Option<&str>) -> StoredFactor {
        StoredFactor {
            salt: Vec::new(),
            key_id: Vec::new(),
            is_confirmed: false,
            created_at: Timestamp::from_unix_micros(0),
            setup_id: setup_id.map(str::to_owned),
        }
    }

    fn is_replaced(outcome: Result<(), AuthError>) -> bool {
        matches!(outcome, Err(AuthError::TwoFactorSetupReplaced))
    }

    #[test]
    fn a_confirm_that_names_no_set_up_passes_whatever_is_stored() {
        assert!(ensure_same_setup(None, None).is_ok());
        assert!(ensure_same_setup(Some(&stored(None)), None).is_ok());
        assert!(ensure_same_setup(Some(&stored(Some(OWN))), None).is_ok());
    }

    #[test]
    fn a_confirm_passes_only_for_the_set_up_it_names() {
        assert!(ensure_same_setup(Some(&stored(Some(OWN))), Some(OWN)).is_ok());
        let upper = OWN.to_ascii_uppercase();
        assert!(ensure_same_setup(Some(&stored(Some(OWN))), Some(&upper)).is_ok());
        assert!(is_replaced(ensure_same_setup(Some(&stored(Some(OTHER))), Some(OWN))));
        assert!(is_replaced(ensure_same_setup(None, Some(OWN))));
        // A set-up begun before set-ups had ids was never named to any client.
        assert!(is_replaced(ensure_same_setup(Some(&stored(None)), Some(OWN))));
    }
}
