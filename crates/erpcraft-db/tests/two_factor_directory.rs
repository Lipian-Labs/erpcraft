// SPDX-License-Identifier: AGPL-3.0-only
//! Setting two-factor sign-in up as a user who signs in through the tenant's directory, against
//! the migrated database: erpcraft-auth run as the application role needs the password of the very
//! account the user is linked to, so a stolen session alone, or with another account of the same
//! directory, sets nothing up. The tests say what the directory answered. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;
mod two_factor_fixture;

use erpcraft_auth::password::Password;
use erpcraft_auth::{
    AuthError, BeginTwoFactor, CredentialRefusal, DirectoryOutcome, SessionTokens, SetupProof,
    TwoFactorSetup, VerifiedDirectoryAccount,
};

use directory_fixture::{DIRECTORY_ID, OTHER_BASE_DN, OTHER_DIRECTORY_ID, USER_NAME, account};
use directory_fixture::{directory, servers};
use provider_fixture::{ADDRESS, EMAIL, Fixture, OTHER_EMAIL, PASSWORD};
use two_factor_fixture::key;

impl Fixture {
    /// The fixture's user signed in through the directory and linked, with no password of their
    /// own.
    async fn with_directory_user() -> (Self, SessionTokens) {
        let f = Self::with_open_directory_link().await;
        let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
        sqlx::query("DELETE FROM user_passwords").execute(&f.db.pool).await.unwrap();
        (f, session)
    }

    /// The user's directory password checked, the directory answering `outcome`.
    async fn check_directory(
        &self,
        outcome: DirectoryOutcome<'_>,
    ) -> Result<VerifiedDirectoryAccount, AuthError> {
        let attempt = self.begin_directory(USER_NAME).await?;
        self.app.finish_directory_check(attempt, self.principal(), outcome).await
    }

    /// Begins a set-up as `session` with `proof`, and the fixture's ERPCraft password typed too.
    async fn begin_with(
        &self,
        session: &SessionTokens,
        proof: Option<VerifiedDirectoryAccount>,
    ) -> Result<TwoFactorSetup, AuthError> {
        let begin = BeginTwoFactor {
            principal: self.principal(),
            access_token: session.access_token.expose(),
            current_password: Some(Password::new(PASSWORD.to_owned())),
            directory_account: proof,
            client_address: ADDRESS,
            key: &key(),
        };
        self.app.begin_two_factor(begin).await
    }

    /// The directory sign-ins still counted as under way.
    async fn under_way(&self) -> i64 {
        let count = sqlx::query_scalar("SELECT count(*) FROM directory_sign_ins");
        count.fetch_one(&self.db.pool).await.unwrap()
    }
}

/// Whether `error` is what a wrong directory password gets.
fn is_refused(error: &AuthError) -> bool {
    matches!(error, AuthError::InvalidCredentials(CredentialRefusal::DirectoryRefused))
}

#[tokio::test]
async fn a_directory_user_sets_it_up_only_with_their_directory_password() {
    let (f, session) = Fixture::with_directory_user().await;
    let needed = f.app.two_factor_setup_proof(f.principal()).await;
    let session_alone = f.begin_with(&session, None).await;
    let ana = account(DIRECTORY_ID, Some(EMAIL));
    let proof = f.check_directory(DirectoryOutcome::Verified(&ana)).await.unwrap();
    let proven = f.begin_with(&session, Some(proof)).await;
    let (attempts, under_way) = (f.attempts().await, f.under_way().await);
    f.finish().await;

    assert_eq!(needed.unwrap(), SetupProof::Directory);
    let refused = session_alone.expect_err("a session alone sets nothing up");
    assert!(matches!(refused, AuthError::DirectoryPasswordRequired), "{refused:?}");
    assert!(proven.is_ok(), "{proven:?}");
    // The sign-in, and nothing of the right password.
    assert_eq!(attempts.len(), 1);
    assert_eq!(under_way, 0);
}

#[tokio::test]
async fn a_wrong_password_and_somebody_elses_account_are_refused_alike_and_recorded() {
    let (f, _session) = Fixture::with_directory_user().await;
    let wrong = f.check_directory(DirectoryOutcome::Refused).await;
    // The thief's own account, even with the user's email on it.
    let other = account(OTHER_DIRECTORY_ID, Some(EMAIL));
    let others = f.check_directory(DirectoryOutcome::Verified(&other)).await;
    let (outcomes, under_way) = (f.outcomes().await, f.under_way().await);
    f.finish().await;

    assert!(is_refused(&wrong.expect_err("a wrong password")));
    assert!(is_refused(&others.expect_err("another account")));
    assert_eq!(outcomes, ["succeeded", "failed", "failed"]);
    assert_eq!(under_way, 0);
}

#[tokio::test]
async fn a_directory_that_is_down_is_held_against_nobody() {
    let (f, _session) = Fixture::with_directory_user().await;
    let down = f.check_directory(DirectoryOutcome::Unavailable).await;
    let (outcomes, under_way) = (f.outcomes().await, f.under_way().await);
    f.finish().await;

    assert!(matches!(down, Err(AuthError::DirectoryUnavailable)), "{down:?}");
    assert_eq!(outcomes, ["succeeded"]);
    assert_eq!(under_way, 0);
}

#[tokio::test]
async fn a_password_the_tenant_no_longer_takes_does_not_stand_in_for_the_directorys() {
    let f = Fixture::with_open_directory_link().await;
    let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let before = f.app.two_factor_setup_proof(f.principal()).await;
    // Passwords go off only while somebody can still manage the tenant with one.
    let ben = f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(ben).await;
    assert!(f.set_passwords(false).await.unwrap());
    let after = f.app.two_factor_setup_proof(f.principal()).await;
    let with_password = f.begin_with(&session, None).await;
    f.finish().await;

    assert_eq!(before.unwrap(), SetupProof::Password);
    assert_eq!(after.unwrap(), SetupProof::Directory);
    assert!(
        matches!(with_password, Err(AuthError::DirectoryPasswordRequired)),
        "{with_password:?}"
    );
}

#[tokio::test]
async fn an_answer_of_a_directory_changed_meanwhile_proves_nothing() {
    let (f, _session) = Fixture::with_directory_user().await;
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    f.set_directory(&directory(&servers(), OTHER_BASE_DN)).await.unwrap();
    let ana = account(DIRECTORY_ID, Some(EMAIL));
    let verified = DirectoryOutcome::Verified(&ana);
    let checked = f.app.finish_directory_check(attempt, f.principal(), verified).await;
    let outcomes = f.outcomes().await;
    f.finish().await;

    assert!(matches!(checked, Err(AuthError::NoSignInProvider)), "{checked:?}");
    assert_eq!(outcomes, ["succeeded"]);
}
