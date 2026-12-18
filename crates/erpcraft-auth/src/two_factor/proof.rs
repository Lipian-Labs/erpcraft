// SPDX-License-Identifier: AGPL-3.0-only
//! What a user must prove, beside their session, to set two-factor sign-in up: that they know the
//! password they sign in with. Without it, whoever holds a stolen session could turn the factor on
//! with an app of their own and lock the user out.
//!
//! The password is ERPCraft's own when the user has one the tenant still takes, else the one of
//! the directory account they are linked to. A user with neither signs in only through an OpenID
//! Connect provider, where no code is asked for, so a factor locks them out of nothing.

use sqlx::{PgConnection, Postgres, Transaction};

use crate::directory::{LinkedAccount, VerifiedDirectoryAccount, linked_account};
use crate::error::AuthError;
use crate::ids::Principal;
use crate::provider::{lock_provider, may_use_password};
use crate::service::AuthService;
use crate::sign_in::VerifiedPassword;

/// Whether user `$2` of tenant `$1` has a password.
const HAS_PASSWORD: &str =
    "SELECT EXISTS (SELECT FROM user_passwords WHERE tenant_id = $1 AND user_id = $2)";

/// Which password setting two-factor sign-in up needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupProof {
    /// The user's ERPCraft password.
    Password,
    /// The password of the user's directory account, checked by the directory.
    Directory,
    /// None: the user signs in only through an OpenID Connect provider.
    Nothing,
}

/// [`SetupProof`], with the account to prove.
enum Needed {
    Password,
    Directory(LinkedAccount),
    Nothing,
}

impl AuthService {
    /// Which password `principal` must give to set two-factor sign-in up, so the server knows
    /// whether to ask the directory. [`AuthService::begin_two_factor`] looks again.
    ///
    /// # Errors
    /// [`AuthError::Database`].
    pub async fn two_factor_setup_proof(
        &self,
        principal: Principal,
    ) -> Result<SetupProof, AuthError> {
        let mut tx = self.begin(principal.tenant_id).await?;
        let needed = self.setup_proof_on(&mut tx, principal).await?;
        tx.commit().await?;
        Ok(needed)
    }

    /// Inside the caller's transaction: which password `principal` must give to set two-factor
    /// sign-in up, the tenant's provider share-locked until the transaction ends. The status reads
    /// it this way ([`AuthService::two_factor_status`]), so it says what a set-up would ask.
    pub(super) async fn setup_proof_on(
        &self,
        conn: &mut PgConnection,
        principal: Principal,
    ) -> Result<SetupProof, AuthError> {
        Ok(match self.needed_on(conn, principal).await? {
            Needed::Password => SetupProof::Password,
            Needed::Directory(_) => SetupProof::Directory,
            Needed::Nothing => SetupProof::Nothing,
        })
    }

    /// Inside the set-up's transaction, under the user's lock: refuses unless the proof that is
    /// needed now was given and still holds.
    pub(super) async fn ensure_proven_on(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        principal: Principal,
        (password, directory): (Option<&VerifiedPassword>, Option<&VerifiedDirectoryAccount>),
    ) -> Result<(), AuthError> {
        match self.needed_on(tx, principal).await? {
            Needed::Password => {
                let proof = password.ok_or(AuthError::CurrentPasswordRequired)?;
                let whose = (principal.tenant_id, principal.user_id);
                self.ensure_password_unchanged_on(tx, whose, proof).await
            }
            Needed::Directory(account) => {
                let is_proven = directory.is_some_and(|proof| proof.proves(principal, &account));
                if is_proven { Ok(()) } else { Err(AuthError::DirectoryPasswordRequired) }
            }
            Needed::Nothing => Ok(()),
        }
    }

    /// What `principal` must prove, the tenant's provider locked until the transaction ends.
    async fn needed_on(
        &self,
        conn: &mut PgConnection,
        principal: Principal,
    ) -> Result<Needed, AuthError> {
        lock_provider(&mut *conn, principal.tenant_id).await?;
        let has_password: bool = sqlx::query_scalar(HAS_PASSWORD)
            .bind(principal.tenant_id.0)
            .bind(principal.user_id.0)
            .fetch_one(&mut *conn)
            .await?;
        if has_password && may_use_password(&mut *conn, principal).await? {
            return Ok(Needed::Password);
        }
        let provider = self.sign_in_provider_on(&mut *conn, principal.tenant_id).await?;
        if provider.is_none_or(|provider| provider.directory().is_none()) {
            return Ok(Needed::Nothing);
        }
        Ok(linked_account(conn, principal).await?.map_or(Needed::Nothing, Needed::Directory))
    }
}
