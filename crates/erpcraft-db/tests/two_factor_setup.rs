// SPDX-License-Identifier: AGPL-3.0-only
//! Turning two-factor sign-in on and off, and the other ways in, against the migrated database
//! (`migrations/20261228090000_two_factor.sql`): erpcraft-auth's set-up steps run as the
//! application role. The current password a set-up needs, a code that confirms it, the other
//! sessions it ends, new recovery codes, turning it off, an operator's reset, a directory sign-in
//! that needs the code too, and an OpenID Connect sign-in that does not. Built only with
//! `--features postgres-tests`.
//!
//! Time comes from a fake clock the tests move; nothing sleeps.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;
mod two_factor_fixture;

use std::time::Duration;

use erpcraft_auth::{
    AuthError, CredentialRefusal, DirectoryOutcome, SecondFactor, TokenRefusal, TwoFactorStatus,
};

use directory_fixture::{DIRECTORY_ID, USER_NAME, account};
use provider_fixture::{EMAIL, Fixture, OTHER_EMAIL, PASSWORD, SUBJECT, identity, token_refusal};
use two_factor_fixture::{WRONG_PASSWORD, key};

#[tokio::test]
async fn a_set_up_needs_the_current_password_and_records_a_wrong_one() {
    let f = Fixture::new().await;
    let key = key();
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let none = f.begin_two_factor(&session, (None, &key)).await;
    let wrong = f.begin_two_factor(&session, (Some(WRONG_PASSWORD), &key)).await;
    let right = f.begin_two_factor(&session, (Some(PASSWORD), &key)).await;
    let outcomes = f.outcomes().await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert!(matches!(none, Err(AuthError::CurrentPasswordRequired)), "{none:?}");
    let refusal = wrong.expect_err("a wrong password is refused");
    assert!(
        matches!(refusal, AuthError::InvalidCredentials(CredentialRefusal::WrongPassword)),
        "{refusal:?}"
    );
    assert_eq!(outcomes, ["succeeded", "failed"]);
    let setup = right.expect("the right password begins it");
    assert!(setup.otpauth_uri().starts_with("otpauth://totp/ERPCraft:ana%40example.com?"));
    // Begun is not on.
    assert!(!status.is_on);
}

#[tokio::test]
async fn a_wrong_code_confirms_nothing_and_counts_as_a_failure() {
    let f = Fixture::new().await;
    let key = key();
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let not_begun = f.app.confirm_two_factor(f.use_two_factor(&session, "123456", Some(&key)));
    let not_begun = not_begun.await;
    let setup = f.begin_two_factor(&session, (Some(PASSWORD), &key)).await.unwrap();
    let wrong = f.wrong_code(setup.secret_base32());
    let refused = f.app.confirm_two_factor(f.use_two_factor(&session, &wrong, Some(&key))).await;
    let outcomes = f.outcomes().await;
    let status = f.two_factor_status().await;
    let still_signs_in = f.sign_in_with_password(EMAIL).await;
    f.finish().await;

    assert!(matches!(not_begun, Err(AuthError::TwoFactorNotStarted)), "{not_begun:?}");
    assert!(matches!(refused, Err(AuthError::SecondFactorRefused)), "{refused:?}");
    assert_eq!(outcomes, ["succeeded", "wrong_code"]);
    assert!(!status.is_on);
    assert!(still_signs_in.is_ok(), "{still_signs_in:?}");
}

#[tokio::test]
async fn guesses_at_a_set_up_left_open_are_limited_from_any_session() {
    let f = Fixture::new().await;
    let key = key();
    let own = f.sign_in_with_password(EMAIL).await.unwrap();
    let stolen = f.sign_in_with_password(EMAIL).await.unwrap();
    let setup = f.begin_two_factor(&own, (Some(PASSWORD), &key)).await.unwrap();
    // Failures count after the last success, and the clock stands still by itself.
    f.clock.advance(Duration::from_secs(1));
    for _ in 0..5 {
        let wrong = f.wrong_code(setup.secret_base32());
        let guess = f.app.confirm_two_factor(f.use_two_factor(&stolen, &wrong, Some(&key))).await;
        assert!(matches!(guess, Err(AuthError::SecondFactorRefused)), "{guess:?}");
    }
    let right = f.code_at(setup.secret_base32(), 0);
    let held = f.app.confirm_two_factor(f.use_two_factor(&stolen, &right, Some(&key))).await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert!(matches!(held, Err(AuthError::AccountLocked { .. })), "{held:?}");
    assert!(!status.is_on);
}

#[tokio::test]
async fn a_set_up_left_open_for_a_quarter_of_an_hour_must_be_begun_again() {
    let f = Fixture::new().await;
    let key = key();
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let setup = f.begin_two_factor(&session, (Some(PASSWORD), &key)).await.unwrap();
    f.clock.advance(Duration::from_mins(15));
    // The access token lasts as long, so a new session confirms.
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let code = f.code_at(setup.secret_base32(), 0);
    let late = f.app.confirm_two_factor(f.use_two_factor(&session, &code, Some(&key))).await;
    f.finish().await;

    assert!(matches!(late, Err(AuthError::TwoFactorNotStarted)), "{late:?}");
}

#[tokio::test]
async fn turning_it_on_ends_the_other_sessions_and_keeps_its_own() {
    let f = Fixture::new().await;
    let other = f.sign_in_with_password(EMAIL).await.unwrap();
    let on = f.turn_on_two_factor(&key()).await;
    let own = f.app.authenticate(f.principal().tenant_id, on.session.access_token.expose()).await;
    let ended = f.app.authenticate(f.principal().tenant_id, other.access_token.expose()).await;
    let status = f.two_factor_status().await;
    let again = f.begin_two_factor(&on.session, (Some(PASSWORD), &key())).await;
    let principal = f.principal();
    f.finish().await;

    assert_eq!(own.unwrap(), principal);
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    assert!(status.is_on);
    assert_eq!(status.recovery_codes_left, 10);
    assert_eq!(on.recovery_codes.len(), 10);
    assert!(matches!(again, Err(AuthError::TwoFactorAlreadyOn)), "{again:?}");
}

#[tokio::test]
async fn a_step_is_refused_to_a_token_of_another_user() {
    let f = Fixture::new().await;
    let key = key();
    f.add_user(OTHER_EMAIL).await;
    let theirs = f.sign_in_with_password(OTHER_EMAIL).await.unwrap();
    let begun = f.begin_two_factor(&theirs, (Some(PASSWORD), &key)).await;
    f.finish().await;

    assert_eq!(token_refusal(begun), TokenRefusal::Unknown);
}

#[tokio::test]
async fn new_recovery_codes_replace_the_old_ones() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let code = f.code_at(&on.secret, 0);
    let replaced = f.app.replace_recovery_codes(f.use_two_factor(&on.session, &code, Some(&key)));
    let new_codes = replaced.await.expect("new codes");
    let old = &on.recovery_codes[0];
    let with_old = f.sign_in_with_factor(SecondFactor { code: Some(old), key: None }).await;
    let new = &new_codes.expose()[0];
    let with_new = f.sign_in_with_factor(SecondFactor { code: Some(new), key: None }).await;
    let events = f.security_events().await;
    f.finish().await;

    assert!(matches!(with_old, Err(AuthError::SecondFactorRefused)), "{with_old:?}");
    assert!(with_new.is_ok(), "{with_new:?}");
    let expected = ["two_factor_enabled", "recovery_codes_replaced", "recovery_code_used"];
    assert_eq!(events, expected);
}

#[tokio::test]
async fn turning_it_off_needs_a_valid_code_and_then_the_password_alone_signs_in() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let wrong = f.wrong_code(&on.secret);
    let refused = f.app.disable_two_factor(f.use_two_factor(&on.session, &wrong, Some(&key))).await;
    let recovery = &on.recovery_codes[0];
    let turned_off = f.app.disable_two_factor(f.use_two_factor(&on.session, recovery, None)).await;
    let alone = f.sign_in_with_password(EMAIL).await;
    let status = f.two_factor_status().await;
    let not_on = f.app.disable_two_factor(f.use_two_factor(&on.session, recovery, None)).await;
    let outcomes = f.outcomes().await;
    let events = f.security_events().await;
    f.finish().await;

    assert!(matches!(refused, Err(AuthError::SecondFactorRefused)), "{refused:?}");
    assert!(turned_off.is_ok(), "{turned_off:?}");
    assert!(alone.is_ok(), "{alone:?}");
    assert_eq!(
        status,
        TwoFactorStatus {
            is_on: false,
            recovery_codes_left: 0,
            is_available: true,
            is_required: false,
        }
    );
    assert!(matches!(not_on, Err(AuthError::TwoFactorNotOn)), "{not_on:?}");
    // The wrong code counts as a failure, as at the sign-in form; the right one records nothing.
    assert_eq!(outcomes, ["succeeded", "wrong_code", "succeeded"]);
    assert_eq!(events, ["two_factor_enabled", "recovery_code_used", "two_factor_disabled"]);
}

#[tokio::test]
async fn an_operator_reset_removes_the_factor_and_ends_every_session() {
    let f = Fixture::new().await;
    let on = f.turn_on_two_factor(&key()).await;
    // A server whose clock is ahead of the operator's started the sessions.
    sqlx::query("UPDATE user_sessions SET created_at = created_at + interval '1 minute'")
        .execute(&f.db.pool)
        .await
        .unwrap();
    let mut tx = f.owner_tx().await;
    let was_on = f.owner.reset_two_factor_on(&mut tx, f.principal()).await;
    tx.commit().await.unwrap();
    let mut tx = f.owner_tx().await;
    let again = f.owner.reset_two_factor_on(&mut tx, f.principal()).await;
    tx.rollback().await.unwrap();
    let ended = f.app.authenticate(f.principal().tenant_id, on.session.access_token.expose()).await;
    let alone = f.sign_in_with_password(EMAIL).await;
    let codes: i64 = sqlx::query_scalar("SELECT count(*) FROM two_factor_recovery_codes")
        .fetch_one(&f.db.pool)
        .await
        .unwrap();
    f.finish().await;

    assert!(was_on.unwrap());
    assert!(!again.unwrap());
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    assert!(alone.is_ok(), "{alone:?}");
    assert_eq!(codes, 0);
}

#[tokio::test]
async fn a_directory_sign_in_needs_the_code_and_keeps_the_link_it_made() {
    let f = Fixture::with_open_directory_link().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let ana = account(DIRECTORY_ID, Some(EMAIL));
    let no_code = f.directory_sign_in_as(&ana).await;
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM provider_links")
        .fetch_one(&f.db.pool)
        .await
        .unwrap();
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    let code = f.code_at(&on.secret, 0);
    let factor = SecondFactor { code: Some(&code), key: Some(&key) };
    let verified = DirectoryOutcome::Verified(&ana);
    let with_code = f.app.finish_directory_sign_in(attempt, verified, factor).await;
    let attempts = f.attempts().await;
    let sessions = f.session_factors().await;
    f.finish().await;

    assert!(matches!(no_code, Err(AuthError::SecondFactorRequired)), "{no_code:?}");
    assert_eq!(links, 1, "the link made stays");
    assert!(with_code.is_ok(), "{with_code:?}");
    let name = Some(USER_NAME.to_owned());
    let tail = [(name.clone(), "code_required".to_owned()), (name, "succeeded".to_owned())];
    assert_eq!(attempts[attempts.len() - 2..], tail);
    let directory = ("provider".to_owned(), Some("totp".to_owned()));
    assert_eq!(sessions.last(), Some(&directory));
}

#[tokio::test]
async fn an_openid_connect_sign_in_needs_no_code() {
    let f = Fixture::with_open_link().await;
    f.turn_on_two_factor(&key()).await;
    let signed_in = f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await;
    let sessions = f.session_factors().await;
    f.finish().await;

    assert!(signed_in.is_ok(), "the provider signs the user in: {signed_in:?}");
    assert_eq!(sessions.last(), Some(&("provider".to_owned(), None)));
}
