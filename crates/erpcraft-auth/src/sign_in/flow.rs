// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/auth.py, LoginManager.authenticate),
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Signing in with an email and a password.
//!
//! As Frappe's `LoginManager.authenticate`: refuse while the address or the account is over its
//! limit, check the password, refuse a disabled user, record a failure for each refusal and a
//! success otherwise (which clears the account's failures). Frappe answers "Invalid login
//! credentials" for a wrong email or password but "User disabled or missing" for a disabled
//! user; ERPCraft answers the same for all three, so nobody learns which emails have accounts or
//! which accounts are disabled. For the same reason the password is always checked against a
//! hash, a dummy one when the email has no user, so a refusal takes as long either way; and the
//! lockout counts per email typed, whether or not anyone has it.
//!
//! The whole attempt is one transaction: the record of a refusal is committed before the error
//! is returned, and a successful sign-in's session commits with its record.
//!
//! Once argon2 has accepted the password, the user is looked at again under a row lock
//! (`recheck.rs`): a password reset or a disable that committed while argon2 ran refuses the
//! attempt (recorded as a failure, as a wrong password is), and one that comes after waits for
//! this sign-in and revokes its session. The same look refuses a right password when the tenant has
//! turned password sign-in off and the user is not one of its local administrators, with the same
//! text and the same record.
//!
//! Then, still under those locks, the second factor (`crate::two_factor`): a user whose factor is
//! on needs a code with the password. None, and the attempt is refused with
//! `SecondFactorRequired` and recorded as `code_required`; a wrong one is recorded as
//! `wrong_code`. A wrong password answers exactly as before, factor or not: nothing about the
//! factor is read until the password is right.

use std::net::IpAddr;

use sqlx::PgConnection;

use crate::error::{AuthError, CredentialRefusal};
use crate::ids::{Principal, TenantId, UserId};
use crate::password::{Password, StoredHash, verify_password};
use crate::service::{AuthService, run_blocking};
use crate::session::{SessionStart, SessionTokens, StartedWith, start_session};
use crate::sign_in::attempts::{Attempt, Outcome, limit_refusal, lock, record};
use crate::sign_in::recheck::recheck;
use crate::two_factor::{FactorVerdict, SecondFactor, check_second_factor};
use crate::user::Email;

/// What a client sends to sign in.
#[derive(Debug)]
pub struct SignIn<'input> {
    /// The email as typed; it is trimmed and lower-cased before it is looked up.
    pub email: &'input str,
    /// The password as typed.
    pub password: Password,
    /// The address the request came from, for the per-address rate limit and the record.
    pub client_address: IpAddr,
    /// The second factor's code, if the client sent one, and the server's key.
    pub second_factor: SecondFactor<'input>,
}

/// A user found by email: their id, whether they are enabled, and their password hash if set.
struct Account {
    id: UserId,
    enabled: bool,
    password_hash: Option<StoredHash>,
}

/// A user whose password was accepted, and the hash it was verified against.
struct Verified {
    user_id: UserId,
    hash: StoredHash,
}

impl AuthService {
    /// Signs in to `tenant`: a new session and its first token pair.
    ///
    /// # Errors
    /// [`AuthError::InvalidCredentials`] for a wrong email, a wrong password, a disabled user or a
    /// password where only a local administrator may use one (one text for all),
    /// [`AuthError::RateLimited`] or [`AuthError::AccountLocked`] when over a limit (the second
    /// one also when the user's wrong codes of the day reached theirs), once the password is right
    /// [`AuthError::SecondFactorRequired`], [`AuthError::SecondFactorRefused`] or
    /// [`AuthError::SecondFactorUnavailable`], or [`AuthError::Database`], [`AuthError::Hashing`],
    /// [`AuthError::Random`], [`AuthError::Task`], [`AuthError::TimeOutOfRange`].
    pub async fn sign_in(
        &self,
        tenant: TenantId,
        request: SignIn<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let email = Email::parse(request.email).ok();
        let mut attempt = Attempt {
            tenant,
            email: email.as_ref().map(Email::as_str),
            client_address: request.client_address,
            now: self.now(),
        };
        let mut tx = self.begin(tenant).await?;
        lock(&mut tx, &attempt).await?;
        if let Some(refusal) = limit_refusal(&mut tx, &attempt).await? {
            record(&mut tx, &attempt, Outcome::Refused).await?;
            tx.commit().await?;
            return Err(refusal);
        }
        let verdict = self.check_credentials(&mut tx, &attempt, request.password).await?;
        let user_id = match verdict {
            Ok(user_id) => user_id,
            Err(refusal) => {
                record(&mut tx, &attempt, Outcome::Failed).await?;
                tx.commit().await?;
                return Err(AuthError::InvalidCredentials(refusal));
            }
        };
        let principal = Principal { tenant_id: tenant, user_id };
        // Read again: the locks and the hash may have waited past the end of a code's time.
        let now = self.now();
        attempt.now = now;
        let verdict = check_second_factor(&mut tx, principal, request.second_factor, now).await?;
        let second_factor = match verdict {
            FactorVerdict::NotOn => None,
            FactorVerdict::Passed(factor) => Some(factor),
            FactorVerdict::Refused(refusal) => return Err(refusal.commit(tx, &attempt).await),
        };
        record(&mut tx, &attempt, Outcome::Succeeded).await?;
        let (client_address, started) = (request.client_address, StartedWith::Password);
        let start = SessionStart { principal, client_address, now, started, second_factor };
        let tokens = start_session(&mut tx, start).await?;
        tx.commit().await?;
        Ok(tokens)
    }

    /// The user the credentials belong to, or why they are refused. The password is checked
    /// against a hash every time (the dummy one when there is no real one), except when it is
    /// longer than sign-in will hash. An accepted password is then checked again against what
    /// is stored now, under a lock on the user's row ([`recheck`]).
    async fn check_credentials(
        &self,
        conn: &mut PgConnection,
        attempt: &Attempt<'_>,
        password: Password,
    ) -> Result<Result<UserId, CredentialRefusal>, AuthError> {
        let account = match attempt.email {
            Some(email) => find_account(conn, attempt.tenant, email).await?,
            None => None,
        };
        let stored = account
            .as_ref()
            .and_then(|account| account.password_hash.clone())
            .unwrap_or_else(|| self.dummy_hash().clone());
        let password_matches = if password.exceeds_sign_in_cap() {
            false
        } else {
            run_blocking(move || verify_password(&password, &stored)).await?
        };
        let accepted = verdict(account.as_ref(), password_matches);
        let verified = match accepted.and_then(|user_id| with_hash(account, user_id)) {
            Ok(verified) => verified,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let principal = Principal { tenant_id: attempt.tenant, user_id: verified.user_id };
        let still = recheck(conn, principal, &verified.hash).await?;
        Ok(still.map(|()| verified.user_id))
    }
}

/// The user of `tenant` with `email`, if any.
async fn find_account(
    conn: &mut PgConnection,
    tenant: TenantId,
    email: &str,
) -> Result<Option<Account>, AuthError> {
    let row: Option<(i64, bool, Option<String>)> = sqlx::query_as(
        "SELECT u.id, u.enabled, user_password_hash(u.tenant_id, u.id) \
           FROM \"user\" AS u \
          WHERE u.tenant_id = $1 AND u.email = $2",
    )
    .bind(tenant.0)
    .bind(email)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, enabled, password_hash)| Account {
        id: UserId(id),
        enabled,
        password_hash: password_hash.map(StoredHash::from_phc),
    }))
}

/// Whether credentials are accepted, from what was found and whether the password matched.
fn verdict(account: Option<&Account>, password_matches: bool) -> Result<UserId, CredentialRefusal> {
    let Some(account) = account else {
        return Err(CredentialRefusal::UnknownEmail);
    };
    if account.password_hash.is_none() {
        return Err(CredentialRefusal::NoPassword);
    }
    if !password_matches {
        return Err(CredentialRefusal::WrongPassword);
    }
    if !account.enabled {
        return Err(CredentialRefusal::UserDisabled);
    }
    Ok(account.id)
}

/// The user `verdict` accepted and the hash their password was verified against.
fn with_hash(account: Option<Account>, user_id: UserId) -> Result<Verified, CredentialRefusal> {
    let hash = account.and_then(|account| account.password_hash);
    hash.map(|hash| Verified { user_id, hash }).ok_or(CredentialRefusal::NoPassword)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(enabled: bool, has_password: bool) -> Account {
        let password_hash = has_password.then(|| StoredHash::from_phc("$argon2id$…".to_owned()));
        Account { id: UserId(7), enabled, password_hash }
    }

    #[test]
    fn the_right_password_of_an_enabled_user_signs_in() {
        assert_eq!(verdict(Some(&account(true, true)), true), Ok(UserId(7)));
    }

    #[test]
    fn every_refusal_is_told_apart_for_the_log() {
        assert_eq!(verdict(None, true), Err(CredentialRefusal::UnknownEmail));
        assert_eq!(verdict(Some(&account(true, false)), true), Err(CredentialRefusal::NoPassword));
        let wrong = verdict(Some(&account(true, true)), false);
        assert_eq!(wrong, Err(CredentialRefusal::WrongPassword));
        let disabled = verdict(Some(&account(false, true)), true);
        assert_eq!(disabled, Err(CredentialRefusal::UserDisabled));
    }

    #[test]
    fn a_disabled_user_with_a_wrong_password_is_just_a_wrong_password() {
        let refusal = verdict(Some(&account(false, true)), false);
        assert_eq!(refusal, Err(CredentialRefusal::WrongPassword));
    }

    #[test]
    fn every_credential_refusal_reads_the_same() {
        let texts: Vec<String> = [
            CredentialRefusal::UnknownEmail,
            CredentialRefusal::NoPassword,
            CredentialRefusal::WrongPassword,
            CredentialRefusal::UserDisabled,
            CredentialRefusal::PasswordSignInOff,
            CredentialRefusal::DirectoryRefused,
            CredentialRefusal::UnusableName,
        ]
        .map(|refusal| AuthError::InvalidCredentials(refusal).to_string())
        .to_vec();
        assert!(texts.iter().all(|text| text == "invalid credentials"), "{texts:?}");
    }
}
