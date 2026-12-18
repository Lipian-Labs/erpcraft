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
//! Turning it off is refused while the tenant's rule requires the user's factor (`required.rs`):
//! after the user's row lock, the tenant's row is share-locked (`lock_provider`, the order every
//! sign-in keeps) and the rule read under it, before the code is checked, so a refusal spends no
//! code. The operator's change of the rule updates that row, so it waits for this step or this
//! step waits for it, and the factor is never turned off under a rule that requires it.
//!
//! The reset is the set-up program's (`erpcraft-admin user reset-two-factor`), as the tables'
//! owner, inside its transaction: there is no route for it, since whoever may write users may set
//! passwords already, and both together would undo the second factor.

use std::net::IpAddr;

use sqlx::{Postgres, Transaction};

use super::caller::{lock_caller, user_email};
use super::check::{FactorRefusal, FactorVerdict, check_second_factor};
use super::key::TwoFactorKey;
use super::recovery::{RecoveryCodes, generate};
use super::required::coverage;
use super::setup::ensure_same_setup;
use super::store::{FactorEvent, delete_factor, read_factor, replace_codes, status, write_event};
use super::types::{SecondFactor, TwoFactorStatus, UseTwoFactor};
use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::{Principal, TenantId};
use crate::provider::lock_provider;
use crate::service::AuthService;
use crate::session::revoke_user_sessions;
use crate::sign_in::{Attempt, Outcome, limit_refusal, lock, lock_user, record};

/// What a step that checks a code does with the factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeUse {
    /// Keeps it on: new recovery codes.
    KeepOn,
    /// Turns it off: refused while the tenant's rule requires it.
    TurnOff,
}

/// A step whose code passed: its transaction, still open, and the time read under its locks.
struct PassedCode {
    tx: Transaction<'static, Postgres>,
    now: Timestamp,
}

/// A step before its code is checked: its transaction, holding a sign-in's lock and the user's.
pub(super) struct OpenStep {
    pub(super) tx: Transaction<'static, Postgres>,
    /// The session of the access token the step came with.
    pub(super) session: i64,
    /// The time, read once the locks were held.
    pub(super) now: Timestamp,
    from: (TenantId, IpAddr),
    email: String,
}

impl OpenStep {
    /// Records `refusal` as a sign-in's is, commits, and gives the error to answer with.
    pub(super) async fn refuse(self, refusal: FactorRefusal) -> AuthError {
        let (tenant, client_address) = self.from;
        let attempt = Attempt { tenant, email: Some(&self.email), client_address, now: self.now };
        refusal.commit(self.tx, &attempt).await
    }
}

impl AuthService {
    /// Whether `principal`'s two-factor sign-in is on, and how many recovery codes they have
    /// left, whether a server with `key` (`None` when it has none) can check their codes,
    /// whether the tenant's rule requires their factor, and which password a set-up would need
    /// (`proof.rs`, read first, under the tenant's share lock, so the rule and the proof are read
    /// as one).
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn two_factor_status(
        &self,
        principal: Principal,
        key: Option<&TwoFactorKey>,
    ) -> Result<TwoFactorStatus, AuthError> {
        let mut tx = self.begin(principal.tenant_id).await?;
        let setup_proof = self.setup_proof_on(&mut tx, principal).await?;
        let on = status(&mut tx, principal).await?;
        let is_required = coverage(&mut tx, principal).await?.is_required;
        tx.commit().await?;
        Ok(match on {
            Some((key_id, recovery_codes_left)) => TwoFactorStatus {
                is_on: true,
                recovery_codes_left,
                is_available: key.is_some_and(|key| key.is_the_one(&key_id)),
                is_required,
                setup_proof,
            },
            None => TwoFactorStatus {
                is_on: false,
                recovery_codes_left: 0,
                is_available: key.is_some(),
                is_required,
                setup_proof,
            },
        })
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
        let PassedCode { mut tx, now } = self.pass_code(request, CodeUse::KeepOn).await?;
        let (codes, hashes) = generate()?;
        replace_codes(&mut tx, (principal, &hashes), now).await?;
        write_event(&mut tx, principal, FactorEvent::RecoveryCodesReplaced).await?;
        tx.commit().await?;
        Ok(codes)
    }

    /// Turns the user's two-factor sign-in off: the factor and its recovery codes are removed.
    ///
    /// # Errors
    /// [`AuthError::TwoFactorRequiredByTenant`] while the tenant's rule requires the user's factor
    /// (checked first, so no code is spent); [`AuthError::TwoFactorNotOn`];
    /// [`AuthError::SecondFactorRefused`] for a wrong code,
    /// [`AuthError::SecondFactorUnavailable`] for a code from the app without the key,
    /// [`AuthError::AccountLocked`] or [`AuthError::RateLimited`] when over a limit (each recorded
    /// as at sign-in); [`AuthError::TokenRefused`] when the access token no longer speaks for the
    /// user; [`AuthError::NotFound`], [`AuthError::Database`], [`AuthError::Random`].
    pub async fn disable_two_factor(&self, request: UseTwoFactor<'_>) -> Result<(), AuthError> {
        let principal = request.principal;
        let PassedCode { mut tx, .. } = self.pass_code(request, CodeUse::TurnOff).await?;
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
    /// documentation); a refusal is recorded and committed before it is returned. To turn the
    /// factor off, the tenant's rule is read first, under the tenant's share lock: a refusal there
    /// records nothing and rolls back.
    async fn pass_code(
        &self,
        request: UseTwoFactor<'_>,
        what: CodeUse,
    ) -> Result<PassedCode, AuthError> {
        let mut step = self.open_step(&request, None).await?;
        if what == CodeUse::TurnOff {
            lock_provider(&mut step.tx, request.principal.tenant_id).await?;
            if coverage(&mut step.tx, request.principal).await?.is_required {
                return Err(AuthError::TwoFactorRequiredByTenant);
            }
        }
        let factor = SecondFactor { code: Some(request.code), key: request.key };
        let verdict = check_second_factor(&mut step.tx, request.principal, factor, step.now);
        match verdict.await? {
            FactorVerdict::Passed(_) => Ok(PassedCode { tx: step.tx, now: step.now }),
            FactorVerdict::NotOn => Err(AuthError::TwoFactorNotOn),
            FactorVerdict::Refused(refusal) => Err(step.refuse(refusal).await),
        }
    }

    /// Opens a step that checks a code: the limits a sign-in obeys, then the caller's session, all
    /// under a sign-in's locks, and the time read once they are held.
    ///
    /// `named_setup` is the id of the set-up a confirm names, `None` for every other step. Over a
    /// limit, a confirm whose set-up is not the one waiting is still told so
    /// ([`AuthError::TwoFactorSetupReplaced`]) and records nothing, as within the limits: its
    /// session and the waiting set-up are read first, under the user's lock. A step that names
    /// the waiting set-up, or none, has its refusal recorded as before.
    pub(super) async fn open_step(
        &self,
        request: &UseTwoFactor<'_>,
        named_setup: Option<&str>,
    ) -> Result<OpenStep, AuthError> {
        let UseTwoFactor { principal, access_token, client_address, .. } = *request;
        let tenant = principal.tenant_id;
        let mut tx = self.begin(tenant).await?;
        let email = user_email(&mut tx, principal).await?;
        let mut attempt =
            Attempt { tenant, email: Some(email.as_str()), client_address, now: self.now() };
        lock(&mut tx, &attempt).await?;
        attempt.now = self.now();
        if let Some(refusal) = limit_refusal(&mut tx, &attempt).await? {
            if named_setup.is_some() {
                lock_caller(&mut tx, (principal, access_token), attempt.now).await?;
                let stored = read_factor(&mut tx, principal).await?;
                ensure_same_setup(stored.as_ref(), named_setup)?;
            }
            record(&mut tx, &attempt, Outcome::Refused).await?;
            tx.commit().await?;
            return Err(refusal);
        }
        let session = lock_caller(&mut tx, (principal, access_token), attempt.now).await?;
        Ok(OpenStep { tx, session, now: self.now(), from: (tenant, client_address), email })
    }
}
