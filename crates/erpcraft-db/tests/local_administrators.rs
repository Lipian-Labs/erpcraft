// SPDX-License-Identifier: AGPL-3.0-only
//! Password sign-in turned off for a tenant, and its local administrators, against the migrated
//! database (`migrations/20261225090000_sign_in_providers.sql`, #102): only a local administrator
//! may use a password then, on every path that takes one, with the text of any wrong password;
//! and the last one who could sign in and manage the system is kept, whichever statement would
//! take them away, two at once included. Built only with `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod provider_fixture;

use erpcraft_auth::password::Password;
use erpcraft_auth::{
    AuthError, CredentialRefusal, CurrentPassword, PasswordCheck, Principal, TokenRefusal, UserId,
};
use sqlx::Executor;

use common::{CHECK_VIOLATION, sqlstate};
use provider_fixture::{
    ADDRESS, EMAIL, Fixture, HERE, ISSUER, OTHER_EMAIL, OTHER_SUBJECT, PASSWORD, SUBJECT,
    credential_refusal, identity, make_system_manager, token_refusal,
};

const NEW_PASSWORD: &str = "a whole new battery staple";

/// A tenant whose passwords are off: Ana is its one local administrator, Ben an ordinary user.
async fn without_passwords() -> (Fixture, UserId) {
    let f = Fixture::with_provider().await;
    let ben = f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(f.user).await;
    assert!(f.set_passwords(false).await.unwrap());
    (f, ben)
}

fn is_last<T>(result: &Result<T, AuthError>) -> bool {
    matches!(result, Err(AuthError::LastLocalAdministrator))
}

/// The check of `user`'s own current password, as a change of it begins.
async fn check_own(f: &Fixture, user: UserId) -> PasswordCheck {
    let check = CurrentPassword {
        principal: Principal { tenant_id: HERE, user_id: user },
        password: Password::new(PASSWORD.to_owned()),
        client_address: ADDRESS,
    };
    f.app.check_current_password(check).await.unwrap()
}

#[tokio::test]
async fn only_a_local_administrator_signs_in_with_a_password_while_it_is_off() {
    let (f, _) = without_passwords().await;
    assert!(f.sign_in_with_password(EMAIL).await.is_ok());
    let refused = f.sign_in_with_password(OTHER_EMAIL).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::PasswordSignInOff);
    let failed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sign_in_attempts WHERE email = $1 AND outcome = 'failed'",
    )
    .bind(OTHER_EMAIL)
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(failed, 1, "recorded as any wrong password");

    assert!(f.set_passwords(true).await.unwrap());
    assert!(f.sign_in_with_password(OTHER_EMAIL).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn turning_it_off_ends_the_password_sessions_of_everybody_else_only() {
    let f = Fixture::with_provider().await;
    let ben = f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(f.user).await;
    f.open_link(ben).await;
    let anas = f.sign_in_with_password(EMAIL).await.unwrap();
    let bens = f.sign_in_with_password(OTHER_EMAIL).await.unwrap();
    let through_provider = f.sign_in_as(&identity(SUBJECT, Some(OTHER_EMAIL))).await.unwrap();
    f.set_passwords(false).await.unwrap();
    let ended = f.app.refresh(HERE, bens.refresh_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    for kept in [anas, through_provider] {
        assert!(f.app.authenticate(HERE, kept.access_token.expose()).await.is_ok());
    }
    f.finish().await;
}

#[tokio::test]
async fn an_ordinary_users_own_password_is_refused_and_a_local_administrators_is_not() {
    let (f, ben) = without_passwords().await;
    match check_own(&f, ben).await {
        PasswordCheck::Refused(pending) => {
            assert_eq!(pending.credential_refusal(), Some(CredentialRefusal::PasswordSignInOff));
            let answer: Result<(), AuthError> = Err(pending.record().await);
            assert_eq!(credential_refusal(answer), CredentialRefusal::PasswordSignInOff);
        }
        PasswordCheck::Verified(_) => panic!("an ordinary user's password was taken"),
    }
    assert!(matches!(check_own(&f, f.user).await, PasswordCheck::Verified(_)));
    f.finish().await;
}

#[tokio::test]
async fn a_password_checked_before_it_was_turned_off_changes_nothing_after() {
    let f = Fixture::with_provider().await;
    let ben = f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(f.user).await;
    let PasswordCheck::Verified(proof) = check_own(&f, ben).await else {
        panic!("the password is right, and everybody may use one");
    };
    f.set_passwords(false).await.unwrap();
    let mut tx = f.app_pool.begin().await.unwrap();
    let late = f.app.ensure_password_unchanged_on(&mut tx, (HERE, ben), &proof).await;
    assert_eq!(credential_refusal(late), CredentialRefusal::PasswordSignInOff);
    tx.rollback().await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn a_new_password_starts_no_session_for_an_ordinary_user() {
    let (f, ben) = without_passwords().await;
    for (user, is_allowed) in [(ben, false), (f.user, true)] {
        let password = Password::new(NEW_PASSWORD.to_owned());
        let prepared = f.app.prepare_password(password).await.unwrap();
        let principal = Principal { tenant_id: HERE, user_id: user };
        let mut tx = f.app_pool.begin().await.unwrap();
        f.app.set_password_on(&mut tx, (HERE, user), &prepared).await.unwrap();
        let started = f
            .app
            .start_session_if_password_unchanged(&mut tx, (principal, ADDRESS), &prepared)
            .await;
        assert_eq!(started.is_ok(), is_allowed, "{started:?}");
        tx.commit().await.unwrap();
    }
    f.finish().await;
}

#[tokio::test]
async fn passwords_go_off_only_with_a_provider_and_somebody_who_could_still_sign_in() {
    let f = Fixture::new().await;
    let no_provider = f.set_passwords(false).await;
    assert!(matches!(no_provider, Err(AuthError::NoSignInProvider)), "{no_provider:?}");
    f.set_provider(ISSUER).await;
    assert!(is_last(&f.set_passwords(false).await), "nobody is on the list");
    // On the list, enabled and with a password, but not a System Manager.
    sqlx::query("INSERT INTO local_administrators VALUES ($1, $2, now())")
        .bind(HERE.0)
        .bind(f.user.0)
        .execute(&f.db.pool)
        .await
        .unwrap();
    assert!(is_last(&f.set_passwords(false).await), "who can't manage the system");
    make_system_manager(&f.db.pool, f.user).await;
    f.owner.disable_user(HERE, f.user).await.unwrap();
    assert!(is_last(&f.set_passwords(false).await), "who is disabled");
    f.owner.enable_user(HERE, f.user).await.unwrap();
    assert!(f.set_passwords(false).await.unwrap());
    assert!(!f.set_passwords(false).await.unwrap(), "it is off already");
    f.finish().await;
}

#[tokio::test]
async fn the_last_local_administrator_is_neither_taken_off_nor_disabled() {
    let (f, ben) = without_passwords().await;
    assert!(is_last(&f.remove_local_admin(f.user).await));
    assert!(is_last(&f.owner.disable_user(HERE, f.user).await));
    // As the server disables a user, too.
    assert!(is_last(&f.app.disable_user(HERE, f.user).await));
    assert!(f.sign_in_with_password(EMAIL).await.is_ok(), "nothing was changed");

    f.add_local_admin(ben).await;
    assert!(f.remove_local_admin(f.user).await.unwrap());
    assert!(is_last(&f.remove_local_admin(ben).await));
    f.owner.disable_user(HERE, f.user).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn one_taken_off_while_it_is_off_is_signed_out() {
    let (f, ben) = without_passwords().await;
    f.add_local_admin(ben).await;
    let bens = f.sign_in_with_password(OTHER_EMAIL).await.unwrap();
    assert!(f.remove_local_admin(ben).await.unwrap());
    let ended = f.app.authenticate(HERE, bens.access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    f.finish().await;
}

#[tokio::test]
async fn postgres_keeps_the_last_one_whatever_the_statement() {
    let (f, _) = without_passwords().await;
    let ana = f.user.0;
    for statement in [
        "DELETE FROM local_administrators WHERE user_id = $1",
        "UPDATE \"user\" SET enabled = false WHERE id = $1",
        "DELETE FROM user_passwords WHERE user_id = $1",
        "DELETE FROM user__roles WHERE parent = $1",
        "DELETE FROM sign_in_providers WHERE $1::bigint IS NOT NULL",
    ] {
        // The superuser holds every privilege: only the triggers refuse. In autocommit, so the
        // deferred one on roles is checked too.
        let refused = sqlx::query(statement).bind(ana).execute(&f.db.pool).await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    assert!(f.sign_in_with_password(EMAIL).await.is_ok());

    // A user's roles are saved by deleting the rows and inserting them again.
    let mut tx = f.db.pool.begin().await.unwrap();
    sqlx::query("DELETE FROM user__roles WHERE parent = $1")
        .bind(ana)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.expect_err("no role came back");
    let mut tx = f.db.pool.begin().await.unwrap();
    sqlx::query(
        "WITH gone AS (DELETE FROM user__roles WHERE parent = $1 RETURNING *) \
         INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
         SELECT tenant_id, parent, idx + 1, \"role\" FROM gone",
    )
    .bind(ana)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.expect("the role came back before the commit");
    f.finish().await;
}

#[tokio::test]
async fn of_two_local_administrators_going_at_once_one_is_kept() {
    let (f, ben) = without_passwords().await;
    f.add_local_admin(ben).await;
    let (first, second) = tokio::join!(f.remove_local_admin(f.user), f.remove_local_admin(ben));
    assert_ne!(first.is_ok(), second.is_ok(), "{first:?} {second:?}");
    assert!(is_last(&first) || is_last(&second), "{first:?} {second:?}");
    assert_eq!(f.db.count("local_administrators").await, 1);
    f.finish().await;
}

#[tokio::test]
async fn of_two_going_at_once_in_serializable_transactions_one_is_kept() {
    let (f, ben) = without_passwords().await;
    f.add_local_admin(ben).await;
    let (mut one, mut two) =
        (f.db.pool.acquire().await.unwrap(), f.db.pool.acquire().await.unwrap());
    for conn in [&mut one, &mut two] {
        conn.execute("BEGIN ISOLATION LEVEL SERIALIZABLE").await.unwrap();
        // The snapshot is taken before either changes anything.
        conn.execute("SELECT count(*) FROM local_administrators").await.unwrap();
    }
    let disable = "UPDATE \"user\" SET enabled = false WHERE id = $1";
    sqlx::query(disable).bind(f.user.0).execute(&mut *one).await.unwrap();
    one.execute("COMMIT").await.unwrap();
    let late = sqlx::query(disable).bind(ben.0).execute(&mut *two).await;
    let state = late.err().as_ref().and_then(sqlstate);
    assert_eq!(state.as_deref(), Some("40001"), "the second must run again, and is refused then");
    two.execute("ROLLBACK").await.unwrap();
    drop((one, two));
    assert!(is_last(&f.owner.disable_user(HERE, ben).await));
    f.finish().await;
}

#[tokio::test]
async fn the_provider_cannot_be_removed_while_it_is_off_but_may_be_changed() {
    let (f, ben) = without_passwords().await;
    let mut tx = f.db.pool.begin().await.unwrap();
    let refused = f.owner.remove_sign_in_provider_on(&mut tx, HERE).await;
    assert!(matches!(refused, Err(AuthError::PasswordSignInOff)), "{refused:?}");
    tx.rollback().await.unwrap();
    let changed = f.set_provider(provider_fixture::OTHER_ISSUER).await;
    assert!(!changed.settings.password_sign_in, "the rule stays as it was");
    f.set_provider(ISSUER).await;
    f.open_link(ben).await;
    let through_provider = f.sign_in_as(&identity(OTHER_SUBJECT, Some(OTHER_EMAIL))).await;
    assert_eq!(through_provider.unwrap().user_id, ben);
    f.finish().await;
}
