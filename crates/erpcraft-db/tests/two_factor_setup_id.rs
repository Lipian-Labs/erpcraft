// SPDX-License-Identifier: AGPL-3.0-only
//! What a client is told about a two-factor set-up, against the migrated database
//! (`migrations/20261230090000_two_factor_setup_id.sql`), erpcraft-auth run as the application
//! role (#119): the status names the password a set-up needs, by the set-up's own rule, for each
//! kind of account; and a confirm that names a set-up's id finishes that set-up only. A replaced
//! set-up is refused before its code is looked at and spends nothing, over a sign-in limit too,
//! the newer one still
//! confirms, a confirm that names no id works as before, and a set-up begun before set-ups had ids
//! confirms only without one. Built only with `--features postgres-tests`.
//!
//! Time comes from a fake clock the tests move; nothing sleeps.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;
mod two_factor_fixture;

use std::time::Duration;

use erpcraft_auth::{AuthError, SetupProof};

use directory_fixture::{DIRECTORY_ID, account};
use provider_fixture::{EMAIL, Fixture, PASSWORD};
use two_factor_fixture::key;

/// How many wrong codes in a row lock the account for a while.
const WRONG_CODES_TO_LOCK: usize = 5;

/// The length of a UUID as Postgres writes it (`8-4-4-4-12` hexadecimal digits).
const UUID_LENGTH: usize = 36;

impl Fixture {
    /// Removes every password, so the user has none of their own.
    async fn remove_passwords(&self) {
        sqlx::query("DELETE FROM user_passwords").execute(&self.db.pool).await.unwrap();
    }
}

/// Whether `outcome` is a confirm refused because its set-up was replaced.
fn is_replaced<T>(outcome: &Result<T, AuthError>) -> bool {
    matches!(outcome, Err(AuthError::TwoFactorSetupReplaced))
}

#[tokio::test]
async fn the_status_names_the_password_of_someone_who_has_their_own() {
    let f = Fixture::new().await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert_eq!(status.setup_proof, SetupProof::Password);
}

#[tokio::test]
async fn the_status_names_the_directory_for_a_linked_account_with_no_password() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    f.remove_passwords().await;
    let status = f.two_factor_status().await;
    let needed = f.app.two_factor_setup_proof(f.principal()).await;
    f.finish().await;

    assert_eq!(status.setup_proof, SetupProof::Directory);
    assert_eq!(needed.unwrap(), status.setup_proof, "the set-up asks what the status says");
}

#[tokio::test]
async fn the_status_names_nothing_for_someone_who_signs_in_only_through_the_provider() {
    let f = Fixture::with_provider().await;
    f.remove_passwords().await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert_eq!(status.setup_proof, SetupProof::Nothing);
}

#[tokio::test]
async fn the_status_names_the_own_password_while_the_tenant_uses_a_directory() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let status = f.two_factor_status().await;
    f.finish().await;

    assert_eq!(status.setup_proof, SetupProof::Password, "the account still has a password");
}

#[tokio::test]
async fn a_confirm_that_names_its_set_up_turns_the_factor_on() {
    let f = Fixture::new().await;
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let setup = f.begin_two_factor(&session, (Some(PASSWORD), &key())).await.unwrap();
    f.settle(setup.secret_base32());
    let code = f.code_at(setup.secret_base32(), 0);
    let confirmed = f.confirm_setup(&session, (&code, Some(setup.setup_id()))).await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert_eq!(setup.setup_id().len(), UUID_LENGTH, "{}", setup.setup_id());
    assert!(confirmed.is_ok(), "{confirmed:?}");
    assert!(status.is_on);
}

#[tokio::test]
async fn a_replaced_set_up_is_refused_before_its_code_and_the_newer_one_still_confirms() {
    let f = Fixture::new().await;
    let first_screen = f.sign_in_with_password(EMAIL).await.unwrap();
    let second_screen = f.sign_in_with_password(EMAIL).await.unwrap();
    let key = key();
    let first = f.begin_two_factor(&first_screen, (Some(PASSWORD), &key)).await.unwrap();
    let second = f.begin_two_factor(&second_screen, (Some(PASSWORD), &key)).await.unwrap();
    f.settle(second.secret_base32());
    let before = f.outcomes().await;
    // A code for the newer secret, typed into the screen that shows the first one.
    let code = f.code_at(second.secret_base32(), 0);
    let replaced = f.confirm_setup(&first_screen, (&code, Some(first.setup_id()))).await;
    let after = f.outcomes().await;
    let still_off = f.two_factor_status().await;
    // The same code: the refusal spent nothing.
    let newer = f.confirm_setup(&second_screen, (&code, Some(second.setup_id()))).await;
    // Once the newer one is on, the first screen's confirm is still the replaced set-up's.
    let late_code = f.code_at(second.secret_base32(), 1);
    let late = f.confirm_setup(&second_screen, (&late_code, Some(first.setup_id()))).await;
    f.finish().await;

    assert_ne!(first.setup_id(), second.setup_id());
    assert!(is_replaced(&replaced), "{replaced:?}");
    assert_eq!(after, before, "nothing recorded");
    assert!(!still_off.is_on);
    assert!(newer.is_ok(), "{newer:?}");
    assert!(is_replaced(&late), "{late:?}");
}

#[tokio::test]
async fn over_the_limit_a_replaced_set_up_is_still_told_so_and_records_nothing() {
    let f = Fixture::new().await;
    let first_screen = f.sign_in_with_password(EMAIL).await.unwrap();
    let second_screen = f.sign_in_with_password(EMAIL).await.unwrap();
    let key = key();
    let first = f.begin_two_factor(&first_screen, (Some(PASSWORD), &key)).await.unwrap();
    let second = f.begin_two_factor(&second_screen, (Some(PASSWORD), &key)).await.unwrap();
    // Failures count after the last success, and the clock stands still by itself.
    f.clock.advance(Duration::from_secs(1));
    for _ in 0..WRONG_CODES_TO_LOCK {
        let wrong = f.wrong_code(second.secret_base32());
        let guess = f.confirm_setup(&second_screen, (&wrong, Some(second.setup_id()))).await;
        assert!(matches!(guess, Err(AuthError::SecondFactorRefused)), "{guess:?}");
    }
    let code = f.code_at(second.secret_base32(), 0);
    let before = f.outcomes().await;
    let replaced = f.confirm_setup(&first_screen, (&code, Some(first.setup_id()))).await;
    let after_replaced = f.outcomes().await;
    let held = f.confirm_setup(&second_screen, (&code, Some(second.setup_id()))).await;
    let after_held = f.outcomes().await;
    f.finish().await;

    assert!(is_replaced(&replaced), "{replaced:?}");
    assert_eq!(after_replaced, before, "nothing recorded");
    assert!(matches!(held, Err(AuthError::AccountLocked { .. })), "{held:?}");
    assert_eq!(after_held.len(), before.len() + 1, "the waiting set-up's refusal is recorded");
    assert_eq!(after_held.last().map(String::as_str), Some("refused"));
}

#[tokio::test]
async fn a_confirm_that_names_no_set_up_works_as_before() {
    let f = Fixture::new().await;
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let setup = f.begin_two_factor(&session, (Some(PASSWORD), &key())).await.unwrap();
    f.settle(setup.secret_base32());
    let code = f.code_at(setup.secret_base32(), 0);
    let confirmed = f.confirm_setup(&session, (&code, None)).await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert!(confirmed.is_ok(), "{confirmed:?}");
    assert!(status.is_on);
}

#[tokio::test]
async fn a_set_up_begun_before_set_ups_had_ids_confirms_only_without_one() {
    let f = Fixture::new().await;
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let setup = f.begin_two_factor(&session, (Some(PASSWORD), &key())).await.unwrap();
    // As a row from before the migration: no id.
    sqlx::query("UPDATE two_factor_secrets SET setup_id = NULL").execute(&f.db.pool).await.unwrap();
    f.settle(setup.secret_base32());
    let code = f.code_at(setup.secret_base32(), 0);
    let named = f.confirm_setup(&session, (&code, Some(setup.setup_id()))).await;
    let unnamed = f.confirm_setup(&session, (&code, None)).await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert!(is_replaced(&named), "{named:?}");
    assert!(unnamed.is_ok(), "the same code still works: {unnamed:?}");
    assert!(status.is_on);
}
