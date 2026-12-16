// SPDX-License-Identifier: AGPL-3.0-only
//! The last step of a directory sign-in, once the directory has answered: the row under way goes,
//! and what the directory said is recorded and acted on, in one transaction, so the sign-in counts
//! as under way or as its outcome, never as neither.
//!
//! - `Refused` is a failure, as a wrong password is, and reads the same.
//! - `Unavailable` records nothing: a directory that is down must not lock anybody out.
//! - `Verified` finds the user by their link, or links them under the same rules and locks as an
//!   OpenID Connect sign-in (`provider/accept.rs`), and starts a session that ends 12 hours later.
//!   Whatever was true before the directory was asked is looked at again under the user's and the
//!   provider's locks: the user is enabled, the tenant's issuer is the identity's, and the
//!   directory's settings are still the ones it was asked with (another base, kind, server list,
//!   service account, secret or CA refuses the sign-in, which links nobody and counts as
//!   nobody's guess). Such a change also takes the rows under way with it, so one that was undone
//!   before the directory answered refuses the sign-in just the same. The time of the link,
//!   the record and the session is read once those locks are held. A right password
//!   whose account goes with no user records a failure: otherwise it could be tried without end,
//!   by somebody who learnt the password but not the user.
//! - Then the user's second factor (`crate::two_factor`), still under those locks, as a password
//!   sign-in checks it: a user whose factor is on needs a code with the directory's password. A
//!   refusal commits what was done so far (the row under way gone, a link just made, which rests
//!   on the directory's word alone and starts no session) and records `code_required` or
//!   `wrong_code`; the client asks the directory again with the code.

use sqlx::{PgConnection, Postgres, Transaction};

use super::types::{DirectoryAttempt, DirectoryOutcome};
use crate::clock::Timestamp;
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::Principal;
use crate::provider::ProviderIdentity;
use crate::service::{AuthService, later};
use crate::session::{SessionStart, SessionTokens, StartedWith, start_session};
use crate::sign_in::{Attempt, Outcome, record};
use crate::token::PROVIDER_SESSION_LIFETIME;
use crate::two_factor::{FactorVerdict, SecondFactor, check_second_factor};

const DELETE_UNDER_WAY: &str = "DELETE FROM directory_sign_ins WHERE tenant_id = $1 AND id = $2";

impl AuthService {
    /// Ends the directory sign-in `attempt` with what the directory said, and `second_factor`,
    /// the code the client sent with the password, if any, for a user whose factor is on.
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] for `Refused` (`DirectoryRefused`) or a disabled user
    /// (`UserDisabled`), [`AuthError::ProviderAccountNotLinked`] when no user goes with the
    /// account, [`AuthError::NoSignInProvider`] when the tenant's directory is no longer the one
    /// asked, [`AuthError::DirectoryUnavailable`] for `Unavailable`,
    /// [`AuthError::SecondFactorRequired`], [`AuthError::SecondFactorRefused`],
    /// [`AuthError::SecondFactorUnavailable`] or [`AuthError::AccountLocked`] from the second
    /// factor, or [`AuthError::Database`], [`AuthError::Random`], [`AuthError::TimeOutOfRange`].
    pub async fn finish_directory_sign_in(
        &self,
        attempt: DirectoryAttempt,
        outcome: DirectoryOutcome<'_>,
        second_factor: SecondFactor<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let mut tx = self.begin(attempt.tenant).await?;
        match outcome {
            DirectoryOutcome::Unavailable => {
                delete_under_way(&mut tx, &attempt).await?;
                tx.commit().await?;
                Err(AuthError::DirectoryUnavailable)
            }
            DirectoryOutcome::Refused => {
                delete_under_way(&mut tx, &attempt).await?;
                let refusal = AuthError::InvalidCredentials(CredentialRefusal::DirectoryRefused);
                let recorded = recorded(&attempt, self);
                refuse(tx, &recorded, refusal).await
            }
            DirectoryOutcome::Verified(identity) => {
                self.verified(tx, &attempt, (identity, second_factor)).await
            }
        }
    }

    /// The session of the user `identity` is, or the refusal, recorded.
    async fn verified(
        &self,
        mut tx: Transaction<'static, Postgres>,
        attempt: &DirectoryAttempt,
        (identity, second_factor): (&ProviderIdentity, SecondFactor<'_>),
    ) -> Result<SessionTokens, AuthError> {
        let tenant = attempt.tenant;
        let resolved = self.resolve_account(&mut tx, (tenant, identity)).await;
        if let Err(error @ AuthError::Database(_)) = resolved {
            return Err(error);
        }
        // Only now, under the provider's lock: a change of the provider locks it before these rows.
        let is_under_way = delete_under_way(&mut tx, attempt).await?;
        let (user_id, now) = match resolved {
            Ok(found) => found,
            Err(error) if counts_as_failure(&error) && !is_under_way => {
                return not_counted(tx, AuthError::NoSignInProvider).await;
            }
            Err(error) if counts_as_failure(&error) => {
                return refuse(tx, &recorded(attempt, self), error).await;
            }
            Err(error @ AuthError::NoSignInProvider) => return not_counted(tx, error).await,
            Err(error) => return Err(error),
        };
        // The provider's row is share-locked now, so what is read here holds until the commit.
        let current = self.sign_in_provider_on(&mut tx, tenant).await?;
        let is_same = current.as_ref().is_some_and(|current| current.asks_as(&attempt.settings));
        if !is_under_way || !is_same {
            // A link made just now rests on the word of a directory no longer asked: it goes too.
            tx.rollback().await?;
            let mut tx = self.begin(tenant).await?;
            delete_under_way(&mut tx, attempt).await?;
            return not_counted(tx, AuthError::NoSignInProvider).await;
        }
        let principal = Principal { tenant_id: tenant, user_id };
        self.start_verified(tx, attempt, (principal, now, second_factor)).await
    }

    /// The last step of a verified sign-in, under the user's and the provider's locks, at `now`:
    /// the second factor, then the record and the session.
    async fn start_verified(
        &self,
        mut tx: Transaction<'static, Postgres>,
        attempt: &DirectoryAttempt,
        (principal, now, second_factor): (Principal, Timestamp, SecondFactor<'_>),
    ) -> Result<SessionTokens, AuthError> {
        let recorded = Attempt { now, ..recorded(attempt, self) };
        let verdict = check_second_factor(&mut tx, principal, second_factor, now).await?;
        let second_factor = match verdict {
            FactorVerdict::NotOn => None,
            FactorVerdict::Passed(factor) => Some(factor),
            FactorVerdict::Refused(refusal) => return Err(refusal.commit(tx, &recorded).await),
        };
        record(&mut tx, &recorded, Outcome::Succeeded).await?;
        let started = StartedWith::Provider { ends_at: later(now, PROVIDER_SESSION_LIFETIME)? };
        let client_address = attempt.client_address;
        let start = SessionStart { principal, client_address, now, started, second_factor };
        let tokens = start_session(&mut tx, start).await?;
        tx.commit().await?;
        Ok(tokens)
    }
}

/// The record of `attempt`, at the time read now.
pub(super) fn recorded<'a>(attempt: &'a DirectoryAttempt, service: &AuthService) -> Attempt<'a> {
    Attempt {
        tenant: attempt.tenant,
        email: Some(&attempt.user_name),
        client_address: attempt.client_address,
        now: service.now(),
    }
}

/// Whether `error`, from finding the user of a verified account, is counted as a failed sign-in.
fn counts_as_failure(error: &AuthError) -> bool {
    matches!(error, AuthError::ProviderAccountNotLinked | AuthError::InvalidCredentials(_))
}

/// Records `recorded` as a failure, commits, and gives `refusal`.
pub(super) async fn refuse<T>(
    mut tx: Transaction<'static, Postgres>,
    recorded: &Attempt<'_>,
    refusal: AuthError,
) -> Result<T, AuthError> {
    record(&mut tx, recorded, Outcome::Failed).await?;
    tx.commit().await?;
    Err(refusal)
}

/// Commits the removal of the row under way, recording nothing: the directory was changed by an
/// administrator meanwhile, which is nobody's guess.
async fn not_counted(
    tx: Transaction<'static, Postgres>,
    refusal: AuthError,
) -> Result<SessionTokens, AuthError> {
    tx.commit().await?;
    Err(refusal)
}

/// Removes the row of `attempt`; `false` when it was gone already: a change of the provider took it,
/// or it was so old that it counted no more.
pub(super) async fn delete_under_way(
    conn: &mut PgConnection,
    attempt: &DirectoryAttempt,
) -> Result<bool, AuthError> {
    let deleted =
        sqlx::query(DELETE_UNDER_WAY).bind(attempt.tenant.0).bind(attempt.id).execute(conn).await?;
    Ok(deleted.rows_affected() > 0)
}
