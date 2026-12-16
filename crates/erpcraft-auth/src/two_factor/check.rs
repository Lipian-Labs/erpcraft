// SPDX-License-Identifier: AGPL-3.0-only
//! The second factor of a sign-in whose password was right, and of the steps that need a valid
//! code: is it on, and does the code given pass?
//!
//! The caller holds the user's row lock (`sign_in/recheck.rs`), and the provider's after it, so the
//! factor is read, and the step or recovery code spent, under them: the same order as every other
//! path that starts a session, so none waits for another in a circle.
//!
//! - No confirmed factor: the password is enough ([`FactorVerdict::NotOn`]).
//! - No code: [`AuthError::SecondFactorRequired`], recorded as `code_required` (neither a failure
//!   nor a success).
//! - Six digits: a code from the app. Refused unchecked, recorded as `refused`, while the user's
//!   wrong codes of the last day have reached their limit. Without the key the factor was set up
//!   under, [`AuthError::SecondFactorUnavailable`], recorded as nothing: never the password alone,
//!   and no lock-out for the server's fault. Otherwise the code of the step before, the current
//!   step or the one after, and that step only if it is newer than the last one taken.
//! - Anything else: a recovery code, spent if it is one of the user's unused ones, with a
//!   `recovery_code_used` event. Taken whatever the limit on codes says.
//! - A wrong, used or expired code of either kind: [`AuthError::SecondFactorRefused`], recorded as
//!   `wrong_code`, a failure towards the account and address limits.
//!
//! Nothing is written on a refusal but its record, which the caller commits
//! ([`FactorRefusal::commit`]).

use sqlx::{Postgres, Transaction};

use super::key::TwoFactorKey;
use super::recovery::hash_of_typed;
use super::store::{
    FactorEvent, StoredFactor, read_factor, spend_recovery_code, spend_step, write_event,
};
use super::totp::{looks_like_code, matching_step, step_at};
use super::types::{SecondFactor, SessionFactor};
use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::Principal;
use crate::sign_in::{Attempt, Outcome, record, wrong_code_lock};

/// What the second factor says.
#[derive(Debug)]
pub(crate) enum FactorVerdict {
    /// The user has no confirmed factor.
    NotOn,
    /// The code passed, and is spent.
    Passed(SessionFactor),
    /// Refused.
    Refused(FactorRefusal),
}

/// A refusal by the second factor, and what to record of it.
#[derive(Debug)]
pub(crate) struct FactorRefusal {
    /// The attempt's outcome, `None` to record nothing.
    record: Option<Outcome>,
    error: AuthError,
}

impl FactorRefusal {
    /// The refusal of a code that is wrong, used or expired, for `principal`.
    pub(crate) fn wrong_code(principal: Principal) -> Self {
        let record = Some(Outcome::WrongCode(principal.user_id));
        Self { record, error: AuthError::SecondFactorRefused }
    }

    /// The refusal when the key is missing or another, recorded as nothing.
    pub(crate) fn unavailable() -> Self {
        Self { record: None, error: AuthError::SecondFactorUnavailable }
    }

    /// Records `attempt` with the refusal's outcome, if it has one, commits `tx`, and gives the
    /// error to answer with.
    ///
    /// # Errors
    /// The refusal's error, or [`AuthError::Database`] if the record or the commit failed (then
    /// nothing is recorded).
    pub(crate) async fn commit(
        self,
        mut tx: Transaction<'static, Postgres>,
        attempt: &Attempt<'_>,
    ) -> AuthError {
        if let Some(outcome) = self.record
            && let Err(error) = record(&mut tx, attempt, outcome).await
        {
            return error;
        }
        match tx.commit().await {
            Ok(()) => self.error,
            Err(error) => AuthError::Database(error),
        }
    }
}

/// The second factor of `principal`, whose row the caller has locked, with `factor` given, at
/// `now` (see the module documentation).
///
/// # Errors
/// [`AuthError::Database`]; a refusal is [`FactorVerdict::Refused`].
pub(crate) async fn check_second_factor(
    tx: &mut Transaction<'static, Postgres>,
    principal: Principal,
    factor: SecondFactor<'_>,
    now: Timestamp,
) -> Result<FactorVerdict, AuthError> {
    let stored = read_factor(tx, principal).await?.filter(|stored| stored.is_confirmed);
    let Some(stored) = stored else {
        return Ok(FactorVerdict::NotOn);
    };
    let Some(code) = factor.code else {
        let record = Some(Outcome::CodeRequired(principal.user_id));
        let error = AuthError::SecondFactorRequired;
        return Ok(FactorVerdict::Refused(FactorRefusal { record, error }));
    };
    if looks_like_code(code) {
        check_app_code(tx, (principal, &stored), (code, factor.key), now).await
    } else {
        check_recovery_code(tx, principal, code, now).await
    }
}

/// A code from the authenticator app.
async fn check_app_code(
    tx: &mut Transaction<'static, Postgres>,
    (principal, stored): (Principal, &StoredFactor),
    (code, key): (&str, Option<&TwoFactorKey>),
    now: Timestamp,
) -> Result<FactorVerdict, AuthError> {
    let step = match limited_code_step(tx, (principal, stored), (code, key), now).await? {
        Ok(step) => step,
        Err(refusal) => return Ok(FactorVerdict::Refused(refusal)),
    };
    Ok(if spend_step(tx, principal, step).await? {
        FactorVerdict::Passed(SessionFactor::Totp)
    } else {
        FactorVerdict::Refused(FactorRefusal::wrong_code(principal))
    })
}

/// The step a code from the app is right for, not spent yet, unless the user's wrong codes of the
/// day hold codes back; or the refusal, not recorded yet. Also what confirms a set-up.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn limited_code_step(
    conn: &mut sqlx::PgConnection,
    (principal, stored): (Principal, &StoredFactor),
    typed: (&str, Option<&TwoFactorKey>),
    now: Timestamp,
) -> Result<Result<u64, FactorRefusal>, AuthError> {
    if let Some(error) = wrong_code_lock(conn, principal, now).await? {
        return Ok(Err(FactorRefusal { record: Some(Outcome::Refused), error }));
    }
    let step = app_code_step((principal, stored), typed, now);
    Ok(step.and_then(|step| step.ok_or_else(|| FactorRefusal::wrong_code(principal))))
}

/// The step whose code `code` is, for `principal`'s `stored` factor at `now`: `Ok(None)` for a
/// wrong code, a refusal when `key` is missing or not the one the factor was set up under.
fn app_code_step(
    (principal, stored): (Principal, &StoredFactor),
    (code, key): (&str, Option<&TwoFactorKey>),
    now: Timestamp,
) -> Result<Option<u64>, FactorRefusal> {
    let key = key.filter(|key| key.is_the_one(&stored.key_id));
    let secret = key.and_then(|key| key.secret_for(principal, &stored.salt));
    let Some(secret) = secret else {
        return Err(FactorRefusal::unavailable());
    };
    Ok(step_at(now).and_then(|now_step| matching_step(secret.as_slice(), code, now_step)))
}

/// A recovery code.
async fn check_recovery_code(
    tx: &mut Transaction<'static, Postgres>,
    principal: Principal,
    code: &str,
    now: Timestamp,
) -> Result<FactorVerdict, AuthError> {
    let is_spent = match hash_of_typed(code) {
        Some(hash) => spend_recovery_code(tx, (principal, &hash), now).await?,
        None => false,
    };
    if !is_spent {
        return Ok(FactorVerdict::Refused(FactorRefusal::wrong_code(principal)));
    }
    write_event(tx, principal, FactorEvent::RecoveryCodeUsed).await?;
    Ok(FactorVerdict::Passed(SessionFactor::RecoveryCode))
}

/// Whether `principal`, whose row the caller has locked, has a confirmed factor.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn factor_is_on(
    conn: &mut sqlx::PgConnection,
    principal: Principal,
) -> Result<bool, AuthError> {
    Ok(read_factor(conn, principal).await?.is_some_and(|stored| stored.is_confirmed))
}
