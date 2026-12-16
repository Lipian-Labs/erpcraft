// SPDX-License-Identifier: AGPL-3.0-only
//! A factor that is on: its status, new recovery codes, turning it off, and an operator's reset.
//!
//! New recovery codes and turning it off need a valid code of either kind, checked as a sign-in
//! checks one (`check.rs`), and in the same lock order: the email's advisory lock a sign-in takes,
//! the time read under it, the account and address limits (refused and recorded as at sign-in),
//! then the caller's session under the user's row lock, then the code. A wrong code is recorded as
//! `wrong_code`, so guessing here counts towards the same limits as at the sign-in form; a right
//! one records nothing, so it clears no failures (only a sign-in does).
//!
//! The reset is the set-up program's (`erpcraft-admin user reset-two-factor`), as the tables'
//! owner, inside its transaction: there is no route for it, since whoever may write users may set
//! passwords already, and both together would undo the second factor.

use sqlx::{Postgres, Transaction};

use super::caller::{lock_caller, user_email};
use super::check::{FactorVerdict, check_second_factor};
use super::recovery::{RecoveryCodes, generate};
use super::store::{FactorEvent, delete_factor, replace_codes, status, write_event};
use super::types::{SecondFactor, TwoFactorStatus, UseTwoFactor};
use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::Principal;
use crate::service::AuthService;
use crate::session::revoke_user_sessions;
use crate::sign_in::{Attempt, Outcome, limit_refusal, lock, lock_user, record};

/// A step whose code passed: its transaction, still open, and the time read under its locks.
struct PassedCode {
    tx: Transaction<'static, Postgres>,
    now: Timestamp,
}

impl AuthService {
    /// Whether `principal`'s two-factor sign-in is on, and how many recovery codes they have left.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn two_factor_status(
        &self,
        principal: Principal,
    ) -> Result<TwoFactorStatus, AuthError> {
        let mut tx = self.begin(principal.tenant_id).await?;
        let (is_on, recovery_codes_left) = status(&mut tx, principal).await?;
        tx.commit().await?;
        Ok(TwoFactorStatus { is_on, recovery_codes_left })
    }

    /// Replaces the user's recovery codes with ten new ones, given once; the old ones stop working.
    ///
    /// # Errors
    /// As [`AuthService::disable_two_factor`].
    pub async fn replace_recovery_codes(
        &self,
        request: UseTwoFactor<'_>,
    ) -> Result<RecoveryCodes, AuthError> {
        let principal = request.principal;
        let PassedCode { mut tx, now } = self.pass_code(request).await?;
        let (codes, hashes) = generate()?;
        replace_codes(&mut tx, (principal, &hashes), now).await?;
        write_event(&mut tx, principal, FactorEvent::RecoveryCodesReplaced).await?;
        tx.commit().await?;
        Ok(codes)
    }

    /// Turns the user's two-factor sign-in off: the factor and its recovery codes are removed.
    ///
    /// # Errors
    /// [`AuthError::TwoFactorNotOn`]; [`AuthError::SecondFactorRefused`] for a wrong code,
    /// [`AuthError::SecondFactorUnavailable`] for a code from the app without the key,
    /// [`AuthError::AccountLocked`] or [`AuthError::RateLimited`] when over a limit (each recorded
    /// as at sign-in); [`AuthError::TokenRefused`] when the access token no longer speaks for the
    /// user; [`AuthError::NotFound`], [`AuthError::Database`], [`AuthError::Random`].
    pub async fn disable_two_factor(&self, request: UseTwoFactor<'_>) -> Result<(), AuthError> {
        let principal = request.principal;
        let PassedCode { mut tx, .. } = self.pass_code(request).await?;
        delete_factor(&mut tx, principal).await?;
        write_event(&mut tx, principal, FactorEvent::Disabled).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Inside the caller's transaction, as the tables' owner (erpcraft-admin), which has set the
    /// tenant: removes `principal`'s factor and recovery codes and ends every session they have.
    /// `false` when it was not on (then the caller should roll back: a set-up never confirmed may
    /// have been removed, and nothing else was done).
    ///
    /// # Errors
    /// [`AuthError::NotFound`] when the user is gone, or [`AuthError::Database`].
    pub async fn reset_two_factor_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        principal: Principal,
    ) -> Result<bool, AuthError> {
        lock_user(tx, principal).await?.ok_or(AuthError::NotFound)?;
        let was_on = delete_factor(tx, principal).await? == Some(true);
        if was_on {
            let whose = (principal.tenant_id, principal.user_id);
            revoke_user_sessions(tx, whose, self.now()).await?;
        }
        Ok(was_on)
    }

    /// The transaction of a step that needs a valid code, once the code passed (see the module
    /// documentation); a refusal is recorded and committed before it is returned.
    async fn pass_code(&self, request: UseTwoFactor<'_>) -> Result<PassedCode, AuthError> {
        let UseTwoFactor { principal, access_token, code, client_address, key } = request;
        let tenant = principal.tenant_id;
        let mut tx = self.begin(tenant).await?;
        let email = user_email(&mut tx, principal).await?;
        let mut attempt =
            Attempt { tenant, email: Some(email.as_str()), client_address, now: self.now() };
        lock(&mut tx, &attempt).await?;
        attempt.now = self.now();
        if let Some(refusal) = limit_refusal(&mut tx, &attempt).await? {
            record(&mut tx, &attempt, Outcome::Refused).await?;
            tx.commit().await?;
            return Err(refusal);
        }
        lock_caller(&mut tx, (principal, access_token), attempt.now).await?;
        let factor = SecondFactor { code: Some(code), key };
        let verdict = check_second_factor(&mut tx, principal, factor, attempt.now).await?;
        match verdict {
            FactorVerdict::Passed(_) => Ok(PassedCode { tx, now: attempt.now }),
            FactorVerdict::NotOn => Err(AuthError::TwoFactorNotOn),
            FactorVerdict::Refused(refusal) => Err(refusal.commit(tx, &attempt).await),
        }
    }
}
