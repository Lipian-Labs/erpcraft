// SPDX-License-Identifier: AGPL-3.0-only
//! The second look a sign-in takes once argon2 has accepted the password: is the user still
//! enabled, is their stored hash still the one the password was verified against, and may they
//! sign in with a password at all?
//!
//! Verifying takes a while on purpose, with no lock held. A password reset or a disable that
//! commits meanwhile revokes every session the user has, but not the one this sign-in is about
//! to start, so without the second look the old password would still buy a fresh session.
//!
//! - The user's row is taken with a no-op `UPDATE` (`SET enabled = enabled`), which locks it
//!   `FOR NO KEY UPDATE`: the mode `set_password_on` locks it in first and the mode
//!   `disable_user_on`'s `UPDATE` takes. Whichever comes first, the other waits. A sign-in that
//!   comes second reads the row as the writer left it (read committed re-reads a row it waited
//!   for) and the hash in a statement of its own, started after the wait, so it sees the new
//!   hash or `enabled = false` and is refused. A writer that comes second runs once the sign-in
//!   has committed: one in read committed (erpcraft-auth's own methods) revokes in a later
//!   statement, which sees the new session; one in `SERIALIZABLE` or repeatable read
//!   (erpcraft-server's writes) holds an older snapshot that would miss the session, but the
//!   row was updated after that snapshot, so its lock or update fails with a serialization
//!   failure and the whole write runs again, seeing the session this time. `FOR SHARE` alone
//!   would order them the same way but leave that last case open: a lock is not a change, so it
//!   raises no serialization failure. The update changes no indexed column (a HOT update), and
//!   `modified_at` stays as it was.
//! - The hash is compared byte for byte, not in constant time: both sides come from the
//!   database, and neither is the password.
//! - No second argon2: the stored text is either the one verified or not.
//! - A tenant may have turned password sign-in off for everybody but its local administrators
//!   (`provider/lock.rs`). That is checked here, last, because every path that starts a password
//!   session, and the change of one's own password, comes through [`recheck`]. The provider's row
//!   is locked after the user's and until the transaction ends, so turning passwords off waits for
//!   a sign-in under way and then revokes its session.

use std::net::IpAddr;

use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::{AuthError, CredentialRefusal};
use crate::ids::Principal;
use crate::password::StoredHash;
use crate::provider::may_use_password;
use crate::service::AuthService;
use crate::session::{SessionStart, SessionTokens, StartedWith, start_session};
use crate::two_factor::factor_is_on;
use crate::user::PreparedPassword;

/// Locks user `$2` of tenant `$1`'s row (`FOR NO KEY UPDATE`) and gives whether they are
/// enabled; no row when they are gone.
const LOCK_USER: &str = "UPDATE \"user\" SET enabled = enabled \
      WHERE tenant_id = $1 AND id = $2 \
  RETURNING enabled";

/// User `$2` of tenant `$1`'s stored hash, or NULL.
const STORED_HASH: &str = "SELECT user_password_hash($1, $2)";

impl AuthService {
    /// Starts a session for `principal` from `client_address`, inside the caller's transaction,
    /// only while `password` is still the user's stored one and the user is still enabled: the last
    /// step of a sign-in, after the password was verified, which [`AuthService::sign_in`] runs on
    /// the hash it verified. Records no sign-in attempt. It takes a `Transaction`, not a bare
    /// connection: in autocommit the row lock would end before the session is inserted, and a reset
    /// could commit in between; the lock holds until the caller commits. Opens no way in: only
    /// [`AuthService::set_password_on`] stores a [`PreparedPassword`], and whoever can set a user's
    /// password can sign in as them anyway. The caller's transaction must have set the tenant
    /// (`crate::set_tenant`, #21).
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] (`WrongPassword` when another hash, or none, is stored
    /// now; `UserDisabled`; `UnknownEmail` when the user is gone; `PasswordSignInOff` when the
    /// tenant takes only its local administrators' passwords), [`AuthError::SecondFactorRequired`]
    /// when the user's two-factor sign-in is on (this path takes no code: they sign in again with
    /// one), [`AuthError::Database`], [`AuthError::Random`], [`AuthError::TimeOutOfRange`].
    pub async fn start_session_if_password_unchanged(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        (principal, client_address): (Principal, IpAddr),
        password: &PreparedPassword,
    ) -> Result<SessionTokens, AuthError> {
        let conn: &mut PgConnection = tx;
        let verdict = recheck(conn, principal, password.stored()).await?;
        verdict.map_err(AuthError::InvalidCredentials)?;
        if factor_is_on(conn, principal).await? {
            return Err(AuthError::SecondFactorRequired);
        }
        let (now, started) = (self.now(), StartedWith::Password);
        let start = SessionStart { principal, client_address, now, started, second_factor: None };
        start_session(conn, start).await
    }
}

/// Whether `principal` may still sign in with a password verified against `verified`, the
/// user's row locked until the caller's transaction ends (see the module documentation). `conn`
/// must be inside a transaction that goes on to start the session: [`AuthService::sign_in`]'s,
/// or the one [`AuthService::start_session_if_password_unchanged`] takes.
///
/// # Errors
/// [`AuthError::Database`]; a refusal is the inner `Err`.
pub(crate) async fn recheck(
    conn: &mut PgConnection,
    principal: Principal,
    verified: &StoredHash,
) -> Result<Result<(), CredentialRefusal>, AuthError> {
    let Some(enabled) = lock_user(&mut *conn, principal).await? else {
        return Ok(Err(CredentialRefusal::UnknownEmail));
    };
    let stored: Option<String> = sqlx::query_scalar(STORED_HASH)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_one(&mut *conn)
        .await?;
    if let Err(refusal) = still_valid(enabled, stored.as_deref(), verified.as_phc()) {
        return Ok(Err(refusal));
    }
    let is_allowed = may_use_password(conn, principal).await?;
    Ok(if is_allowed { Ok(()) } else { Err(CredentialRefusal::PasswordSignInOff) })
}

/// Locks `principal`'s row until the caller's transaction ends, against a disable, a password
/// reset and another sign-in's look (see the module documentation), and gives whether they are
/// enabled; `None` when they are gone.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn lock_user(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Option<bool>, AuthError> {
    let enabled = sqlx::query_scalar(LOCK_USER)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    Ok(enabled)
}

/// The verdict from what is stored now: the hash first, as `verdict` checks the password
/// before the enabled flag.
fn still_valid(
    enabled: bool,
    stored: Option<&str>,
    verified: &str,
) -> Result<(), CredentialRefusal> {
    if stored != Some(verified) {
        return Err(CredentialRefusal::WrongPassword);
    }
    if !enabled {
        return Err(CredentialRefusal::UserDisabled);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERIFIED: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA";
    const REPLACED: &str = "$argon2id$v=19$m=19456,t=2,p=1$b3RoZXI$b3RoZXI";

    #[test]
    fn the_hash_verified_of_an_enabled_user_still_signs_in() {
        assert_eq!(still_valid(true, Some(VERIFIED), VERIFIED), Ok(()));
    }

    #[test]
    fn a_hash_replaced_or_removed_meanwhile_is_a_wrong_password() {
        let replaced = still_valid(true, Some(REPLACED), VERIFIED);
        assert_eq!(replaced, Err(CredentialRefusal::WrongPassword));
        assert_eq!(still_valid(true, None, VERIFIED), Err(CredentialRefusal::WrongPassword));
    }

    #[test]
    fn a_user_disabled_meanwhile_is_refused() {
        let disabled = still_valid(false, Some(VERIFIED), VERIFIED);
        assert_eq!(disabled, Err(CredentialRefusal::UserDisabled));
    }
}
