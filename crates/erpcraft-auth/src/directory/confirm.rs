// SPDX-License-Identifier: AGPL-3.0-only
//! A signed-in user's own directory password, checked again before a change that could lock them
//! out (turning two-factor sign-in on): [`AuthService::finish_directory_check`].
//!
//! It is a directory sign-in up to its last step: the server begins it with
//! [`AuthService::begin_directory_sign_in`], so it obeys the same limits and counts as under way,
//! asks the directory, and ends it here instead of with a session. `Refused` is recorded as a
//! failure and `Unavailable` as nothing, as at sign-in. `Verified` must be the very account the
//! user is linked to: somebody holding a stolen session and a directory account of their own gets
//! the answer of a wrong password, recorded as one. Nothing is linked here, and a right password
//! records nothing, as [`AuthService::check_current_password`] records nothing: only a sign-in
//! clears an account's failures.

use sqlx::{PgConnection, Postgres, Transaction};

use super::finish::{delete_under_way, recorded, refuse};
use super::types::{DirectoryAttempt, DirectoryOutcome};
use crate::error::{AuthError, CredentialRefusal};
use crate::ids::Principal;
use crate::provider::{ProviderIdentity, lock_provider};
use crate::service::AuthService;
use crate::sign_in::lock_user;

/// The account user `$2` of tenant `$1` is linked to.
const FIND_LINK: &str =
    "SELECT issuer, subject FROM provider_links WHERE tenant_id = $1 AND user_id = $2";

/// Proof that a user's directory password was checked: the user and the account the directory
/// answered with. Made only by [`AuthService::finish_directory_check`]; `Debug` shows nothing of
/// the account.
pub struct VerifiedDirectoryAccount {
    principal: Principal,
    account: LinkedAccount,
}

/// The directory account a user is linked to.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct LinkedAccount {
    issuer: String,
    subject: String,
}

impl VerifiedDirectoryAccount {
    /// Whether this is proof for `principal`, linked to `account` now.
    pub(crate) fn proves(&self, principal: Principal, account: &LinkedAccount) -> bool {
        self.principal == principal && self.account == *account
    }
}

impl std::fmt::Debug for VerifiedDirectoryAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedDirectoryAccount")
            .field("principal", &self.principal)
            .finish_non_exhaustive()
    }
}

impl AuthService {
    /// Ends `attempt`, begun for the signed-in user `principal`, with what the directory said:
    /// the proof that they typed the password of the account they are linked to.
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] for `Refused` or another account than the user's
    /// (`DirectoryRefused`) or a disabled user (`UserDisabled`), recorded as failures;
    /// [`AuthError::NoSignInProvider`] when the tenant's directory is no longer the one asked and
    /// [`AuthError::DirectoryUnavailable`] for `Unavailable`, recorded as nothing;
    /// [`AuthError::NotFound`] if the user is gone; [`AuthError::Database`].
    pub async fn finish_directory_check(
        &self,
        attempt: DirectoryAttempt,
        principal: Principal,
        outcome: DirectoryOutcome<'_>,
    ) -> Result<VerifiedDirectoryAccount, AuthError> {
        let mut tx = self.begin(attempt.tenant).await?;
        match outcome {
            DirectoryOutcome::Unavailable => {
                delete_under_way(&mut tx, &attempt).await?;
                tx.commit().await?;
                Err(AuthError::DirectoryUnavailable)
            }
            DirectoryOutcome::Refused => {
                delete_under_way(&mut tx, &attempt).await?;
                refuse(tx, &recorded(&attempt, self), refused()).await
            }
            DirectoryOutcome::Verified(identity) => {
                self.confirm_account(tx, &attempt, (principal, identity)).await
            }
        }
    }

    /// The proof that `identity` is `principal`'s account, or the refusal, recorded. Takes the
    /// locks of a directory sign-in in its order: the user, the provider, the row under way.
    async fn confirm_account(
        &self,
        mut tx: Transaction<'static, Postgres>,
        attempt: &DirectoryAttempt,
        (principal, identity): (Principal, &ProviderIdentity),
    ) -> Result<VerifiedDirectoryAccount, AuthError> {
        if principal.tenant_id != attempt.tenant {
            delete_under_way(&mut tx, attempt).await?;
            return refuse(tx, &recorded(attempt, self), refused()).await;
        }
        let is_enabled = lock_user(&mut tx, principal).await?;
        lock_provider(&mut tx, attempt.tenant).await?;
        let is_under_way = delete_under_way(&mut tx, attempt).await?;
        let current = self.sign_in_provider_on(&mut tx, attempt.tenant).await?;
        let is_same = current.as_ref().is_some_and(|current| current.asks_as(&attempt.settings));
        if !is_under_way || !is_same {
            // An administrator changed the directory meanwhile: nobody's guess, so not recorded.
            tx.commit().await?;
            return Err(AuthError::NoSignInProvider);
        }
        if !is_enabled.ok_or(AuthError::NotFound)? {
            let disabled = AuthError::InvalidCredentials(CredentialRefusal::UserDisabled);
            return refuse(tx, &recorded(attempt, self), disabled).await;
        }
        let answered =
            LinkedAccount { issuer: identity.issuer.clone(), subject: identity.subject.clone() };
        if linked_account(&mut tx, principal).await?.as_ref() != Some(&answered) {
            return refuse(tx, &recorded(attempt, self), refused()).await;
        }
        tx.commit().await?;
        Ok(VerifiedDirectoryAccount { principal, account: answered })
    }
}

/// What a wrong password, and somebody else's right one, is answered with.
const fn refused() -> AuthError {
    AuthError::InvalidCredentials(CredentialRefusal::DirectoryRefused)
}

/// The account `principal` is linked to, if any.
pub(crate) async fn linked_account(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Option<LinkedAccount>, AuthError> {
    let row: Option<(String, String)> = sqlx::query_as(FIND_LINK)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(issuer, subject)| LinkedAccount { issuer, subject }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{TenantId, UserId};

    fn account(subject: &str) -> LinkedAccount {
        LinkedAccount { issuer: "ldap:dc=secret".to_owned(), subject: subject.to_owned() }
    }

    #[test]
    fn a_proof_holds_only_for_its_user_and_its_account_and_shows_neither() {
        let ana = Principal { tenant_id: TenantId(1), user_id: UserId(2) };
        let bea = Principal { tenant_id: TenantId(1), user_id: UserId(3) };
        let proof = VerifiedDirectoryAccount { principal: ana, account: account("secret-id") };
        assert!(proof.proves(ana, &account("secret-id")));
        assert!(!proof.proves(bea, &account("secret-id")));
        assert!(!proof.proves(ana, &account("another-id")));
        assert!(!format!("{proof:?}").contains("secret"));
    }
}
