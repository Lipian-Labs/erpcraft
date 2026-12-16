// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with a second factor, against the migrated database
//! (`migrations/20261228090000_two_factor.sql`): erpcraft-auth's password sign-in runs as the
//! application role for a user whose two-factor sign-in is on. A right password and no code, a
//! code from the app (one step either side, once only, also from two sign-ins at once), a
//! recovery code typed in any form, the limit on wrong codes over a day, a server without the
//! key, the session-start step that takes no code, and Postgres refusing a password session
//! without a factor. Built only with `--features postgres-tests`.
//!
//! Time comes from a fake clock the tests move; nothing sleeps.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod provider_fixture;
mod two_factor_fixture;

use std::time::Duration;

use erpcraft_auth::clock::Clock as _;
use erpcraft_auth::password::Password;
use erpcraft_auth::{AuthError, CredentialRefusal, SecondFactor};

use common::{CHECK_VIOLATION, sqlstate};
use provider_fixture::{ADDRESS, Fixture};
use two_factor_fixture::{STEP, WRONG_PASSWORD, key, other_key};

/// How far the clock moves after each wrong code, so the account's lockout (5 failures within 15
/// minutes) never holds while the wrong codes of a day are gathered.
const BETWEEN_WRONG_CODES: Duration = Duration::from_mins(4);

#[tokio::test]
async fn a_right_password_without_a_code_is_refused_and_a_wrong_one_answers_as_before() {
    let f = Fixture::new().await;
    let key = key();
    f.turn_on_two_factor(&key).await;
    let before = f.outcomes().await.len();
    let no_code = f.sign_in_with_factor(SecondFactor { code: None, key: Some(&key) }).await;
    let wrong_password = f.sign_in_typed(WRONG_PASSWORD, SecondFactor::NONE).await;
    let outcomes = f.outcomes().await;
    f.finish().await;

    assert!(matches!(no_code, Err(AuthError::SecondFactorRequired)), "{no_code:?}");
    let refusal = wrong_password.expect_err("a wrong password is refused");
    assert!(
        matches!(refusal, AuthError::InvalidCredentials(CredentialRefusal::WrongPassword)),
        "{refusal:?}"
    );
    assert_eq!(outcomes[before..], ["code_required", "failed"]);
}

#[tokio::test]
async fn a_code_from_the_app_signs_in_once_and_marks_its_session() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let code = f.code_at(&on.secret, 0);
    let first = f.sign_in_with_factor(SecondFactor { code: Some(&code), key: Some(&key) }).await;
    let again = f.sign_in_with_factor(SecondFactor { code: Some(&code), key: Some(&key) }).await;
    let outcomes = f.outcomes().await;
    let sessions = f.session_factors().await;
    f.finish().await;

    assert!(first.is_ok(), "{first:?}");
    assert!(matches!(again, Err(AuthError::SecondFactorRefused)), "{again:?}");
    assert_eq!(outcomes[outcomes.len() - 2..], ["succeeded", "wrong_code"]);
    let totp = ("password".to_owned(), Some("totp".to_owned()));
    assert_eq!(sessions.last(), Some(&totp));
}

#[tokio::test]
async fn codes_one_step_either_side_are_taken_and_only_ever_a_later_one() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    // Two steps past the one the set-up was confirmed with, so the step before is a new one.
    f.clock.advance(STEP);
    let mut results = Vec::new();
    for steps in [-2, 2, -1, 1, 0] {
        let code = f.code_at(&on.secret, steps);
        let factor = SecondFactor { code: Some(&code), key: Some(&key) };
        results.push((steps, f.sign_in_with_factor(factor).await.is_ok()));
    }
    f.finish().await;

    // Two steps away is too far; the step before is taken, then the one after; the current
    // one, older than the one after, is refused.
    assert_eq!(results, [(-2, false), (2, false), (-1, true), (1, true), (0, false)]);
}

#[tokio::test]
async fn one_code_sent_twice_at_once_starts_one_session() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let code = f.code_at(&on.secret, 0);
    let factor = SecondFactor { code: Some(&code), key: Some(&key) };
    let (one, two) = tokio::join!(f.sign_in_with_factor(factor), f.sign_in_with_factor(factor));
    let sessions = f.session_factors().await;
    f.finish().await;

    let started = [&one, &two].iter().filter(|result| result.is_ok()).count();
    assert_eq!(started, 1, "{one:?} {two:?}");
    let refused = if one.is_ok() { two } else { one };
    assert!(matches!(refused, Err(AuthError::SecondFactorRefused)), "{refused:?}");
    let with_code = sessions.iter().filter(|(_, factor)| factor.is_some()).count();
    assert_eq!(with_code, 1, "{sessions:?}");
}

#[tokio::test]
async fn a_recovery_code_signs_in_once_typed_in_any_form_even_without_the_key() {
    let f = Fixture::new().await;
    let on = f.turn_on_two_factor(&key()).await;
    let shown = &on.recovery_codes[0];
    let typed = shown.replace('-', " ").to_lowercase();
    let first = f.sign_in_with_factor(SecondFactor { code: Some(&typed), key: None }).await;
    let again = f.sign_in_with_factor(SecondFactor { code: Some(shown), key: None }).await;
    let status = f.two_factor_status().await;
    let events = f.security_events().await;
    let sessions = f.session_factors().await;
    f.finish().await;

    assert!(first.is_ok(), "{first:?}");
    assert!(matches!(again, Err(AuthError::SecondFactorRefused)), "{again:?}");
    assert!(status.is_on);
    assert_eq!(status.recovery_codes_left, 9);
    assert_eq!(events, ["two_factor_enabled", "recovery_code_used"]);
    let recovery = ("password".to_owned(), Some("recovery_code".to_owned()));
    assert_eq!(sessions.last(), Some(&recovery));
}

#[tokio::test]
async fn ten_wrong_codes_in_a_day_hold_back_codes_from_the_app_but_not_recovery_codes() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let first_wrong = f.clock.now();
    for _ in 0..10 {
        // Five steps ahead: never one of the three taken.
        let wrong = f.code_at(&on.secret, 5);
        let refused = f.sign_in_with_factor(SecondFactor { code: Some(&wrong), key: Some(&key) });
        assert!(matches!(refused.await, Err(AuthError::SecondFactorRefused)));
        f.clock.advance(BETWEEN_WRONG_CODES);
    }
    let right = f.code_at(&on.secret, 0);
    let held = f.sign_in_with_factor(SecondFactor { code: Some(&right), key: Some(&key) }).await;
    let recovery = &on.recovery_codes[0];
    let with_recovery = f.sign_in_with_factor(SecondFactor { code: Some(recovery), key: None });
    let with_recovery = with_recovery.await;
    let a_day_on = first_wrong.checked_add(Duration::from_hours(24)).unwrap();
    f.clock.advance(Duration::from_hours(24) - BETWEEN_WRONG_CODES * 10);
    let later = f.code_at(&on.secret, 0);
    let factor = SecondFactor { code: Some(&later), key: Some(&key) };
    let next_day = f.sign_in_with_factor(factor).await;
    f.finish().await;

    match held {
        Err(AuthError::AccountLocked { retry_at }) => assert_eq!(retry_at, a_day_on),
        other => panic!("expected the codes held back, got {other:?}"),
    }
    assert!(with_recovery.is_ok(), "{with_recovery:?}");
    assert!(next_day.is_ok(), "{next_day:?}");
}

#[tokio::test]
async fn without_the_key_a_code_from_the_app_is_unavailable_and_held_against_nobody() {
    let f = Fixture::new().await;
    let on = f.turn_on_two_factor(&key()).await;
    let before = f.outcomes().await.len();
    let code = f.code_at(&on.secret, 0);
    let no_key = f.sign_in_with_factor(SecondFactor { code: Some(&code), key: None }).await;
    let wrong_key = other_key();
    let factor = SecondFactor { code: Some(&code), key: Some(&wrong_key) };
    let another_key = f.sign_in_with_factor(factor).await;
    let after = f.outcomes().await.len();
    f.finish().await;

    assert!(matches!(no_key, Err(AuthError::SecondFactorUnavailable)), "{no_key:?}");
    assert!(matches!(another_key, Err(AuthError::SecondFactorUnavailable)), "{another_key:?}");
    assert_eq!(after, before, "nothing is recorded");
}

#[tokio::test]
async fn the_session_start_that_takes_no_code_refuses_a_user_with_the_factor_on() {
    let f = Fixture::new().await;
    f.turn_on_two_factor(&key()).await;
    let prepared = f.app.prepare_password(Password::new(WRONG_PASSWORD.to_owned())).await.unwrap();
    let mut tx = f.owner_tx().await;
    f.owner.set_password_on(&mut tx, (f.principal().tenant_id, f.user), &prepared).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = f.app_tx().await;
    let from = (f.principal(), ADDRESS);
    let started = f.app.start_session_if_password_unchanged(&mut tx, from, &prepared).await;
    tx.rollback().await.unwrap();
    f.finish().await;

    assert!(matches!(started, Err(AuthError::SecondFactorRequired)), "{started:?}");
}

#[tokio::test]
async fn postgres_refuses_a_password_session_without_a_factor_for_a_user_who_has_one() {
    let f = Fixture::new().await;
    f.turn_on_two_factor(&key()).await;
    let insert = |second_factor: Option<&'static str>| {
        sqlx::query(
            "INSERT INTO user_sessions \
               (tenant_id, user_id, client_address, created_at, expires_at, started_with, \
                second_factor) \
             VALUES ($1, $2, '192.0.2.1', now(), now() + interval '1 day', 'password', $3)",
        )
        .bind(f.principal().tenant_id.0)
        .bind(f.user.0)
        .bind(second_factor)
    };
    let mut tx = f.app_tx().await;
    let refused = insert(None).execute(&mut *tx).await;
    tx.rollback().await.unwrap();
    let mut tx = f.app_tx().await;
    let with_factor = insert(Some("totp")).execute(&mut *tx).await;
    tx.rollback().await.unwrap();
    f.finish().await;

    let error = refused.expect_err("a password session without a factor is refused");
    assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION));
    let constraint = error.as_database_error().and_then(|db| db.constraint());
    assert_eq!(constraint, Some("user_sessions_need_second_factor"));
    assert!(with_factor.is_ok(), "{with_factor:?}");
}

#[tokio::test]
async fn the_last_step_taken_and_a_used_recovery_code_never_go_back() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let recovery = &on.recovery_codes[0];
    let used = f.sign_in_with_factor(SecondFactor { code: Some(recovery), key: None }).await;
    assert!(used.is_ok(), "{used:?}");
    let mut tx = f.owner_tx().await;
    let step_back = sqlx::query("UPDATE two_factor_secrets SET last_used_step = 0")
        .execute(&mut *tx)
        .await;
    tx.rollback().await.unwrap();
    let mut tx = f.owner_tx().await;
    let unused_again = sqlx::query(
        "UPDATE two_factor_recovery_codes SET used_at = NULL WHERE used_at IS NOT NULL",
    )
    .execute(&mut *tx)
    .await;
    tx.rollback().await.unwrap();
    f.finish().await;

    for (result, constraint) in [
        (step_back, "two_factor_secrets_forward_only"),
        (unused_again, "two_factor_recovery_codes_used_once"),
    ] {
        let error = result.expect_err("the change is refused");
        assert_eq!(sqlstate(&error).as_deref(), Some(CHECK_VIOLATION));
        assert_eq!(error.as_database_error().and_then(|db| db.constraint()), Some(constraint));
    }
}

#[tokio::test]
async fn a_step_ahead_of_the_clock_waits_for_the_clock() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    let ahead = f.code_at(&on.secret, 1);
    let taken = f.sign_in_with_factor(SecondFactor { code: Some(&ahead), key: Some(&key) }).await;
    f.clock.advance(STEP);
    let same_step = f.code_at(&on.secret, 0);
    let factor = SecondFactor { code: Some(&same_step), key: Some(&key) };
    let replayed = f.sign_in_with_factor(factor).await;
    f.finish().await;

    assert!(taken.is_ok(), "{taken:?}");
    // The step taken early is the current one now: its code works no more.
    assert_eq!(ahead, same_step);
    assert!(matches!(replayed, Err(AuthError::SecondFactorRefused)), "{replayed:?}");
}
