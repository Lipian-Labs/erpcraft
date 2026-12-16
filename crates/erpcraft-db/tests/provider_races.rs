// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in while an administrator changes how the tenant signs in, against the migrated
//! database (`migrations/20261225090000_sign_in_providers.sql`, #102): whichever comes second
//! waits, and what it then does takes the first into account. Built only with
//! `--features postgres-tests`.
//!
//! Each test holds one step back with a lock of its own and goes on once Postgres says how many
//! sessions wait, so nothing depends on how fast a step is.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;

use std::time::Duration;

use erpcraft_auth::{
    AuthError, DirectoryOutcome, NewSignInDirectory, ProviderChange, TokenRefusal,
};
use sqlx::{Connection, PgConnection};

use directory_fixture::{BASE_DN, DIRECTORY_ID, USER_NAME, account, directory, servers};
use provider_fixture::{
    A_WEEK, EMAIL, Fixture, HERE, ISSUER, OTHER_EMAIL, OTHER_SUBJECT, SUBJECT, VERIFIER, identity,
    token_refusal,
};

/// How often to look again at who waits, and for how long at most.
const A_LOOK: Duration = Duration::from_millis(10);
const LOOKS: u32 = 1_000;

/// A connection of its own to the test's database: the pool's two are busy with the steps.
async fn watcher(f: &Fixture) -> PgConnection {
    PgConnection::connect_with(&f.db.admin.clone().database(&f.db.name)).await.unwrap()
}

/// Returns once `count` sessions of the test's database wait for a lock.
async fn until_waiting(conn: &mut PgConnection, count: i64) {
    for _ in 0..LOOKS {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
              WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        if waiting == count {
            return;
        }
        tokio::time::sleep(A_LOOK).await;
    }
    panic!("never saw {count} sessions waiting for a lock");
}

#[tokio::test]
async fn the_first_provider_waits_for_a_password_sign_in_that_found_none() {
    let f = Fixture::new().await;
    f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(f.user).await;
    // Holds the sign-in back at the insert of its session: it has read the password rule.
    let mut held = f.db.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE user_sessions IN SHARE MODE").execute(&mut *held).await.unwrap();
    let operator = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        f.set_provider(ISSUER).await;
        f.set_passwords(false).await
    };
    let release = async {
        let mut conn = watcher(&f).await;
        until_waiting(&mut conn, 2).await;
        let providers = sqlx::query_scalar("SELECT count(*) FROM sign_in_providers");
        let providers: i64 = providers.fetch_one(&mut conn).await.unwrap();
        assert_eq!(providers, 0, "the provider waits");
        held.commit().await.unwrap();
    };
    let (session, is_off, ()) =
        tokio::join!(f.sign_in_with_password(OTHER_EMAIL), operator, release);
    assert!(is_off.unwrap());
    let ended = f.app.authenticate(HERE, session.unwrap().access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    assert!(f.sign_in_with_password(EMAIL).await.is_ok(), "a local administrator still may");
    f.finish().await;
}

#[tokio::test]
async fn a_directory_set_after_waiting_for_another_change_is_compared_with_what_that_left() {
    let f = Fixture::with_directory().await;
    let servers = servers();
    let wanted = directory(&servers, BASE_DN);
    // Only a setting in the directory's own row changes: the provider's row stays as it was.
    let mut changing = f.db.pool.begin().await.unwrap();
    let other = NewSignInDirectory { bind_dn: "CN=other,DC=Contoso,DC=com", ..wanted };
    f.owner.set_sign_in_directory_on(&mut changing, (HERE, &other)).await.unwrap();
    let release = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        changing.commit().await.unwrap();
    };
    let (set, ()) = tokio::join!(f.set_directory(&wanted), release);
    assert_eq!(set.unwrap().change, ProviderChange::Changed);
    let stored: String = sqlx::query_scalar("SELECT bind_dn::text FROM sign_in_directories")
        .fetch_one(&f.db.pool)
        .await
        .unwrap();
    assert_eq!(stored, wanted.bind_dn);
    f.finish().await;
}

#[tokio::test]
async fn a_directory_changed_and_changed_back_while_a_sign_in_begins_refuses_it() {
    let f = Fixture::with_open_directory_link().await;
    // Holds the sign-in back at its row: it has read the settings.
    sqlx::raw_sql(
        "CREATE FUNCTION hold() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN PERFORM pg_advisory_xact_lock(103); RETURN NEW; END $$; \
         CREATE TRIGGER hold BEFORE INSERT ON directory_sign_ins \
             FOR EACH ROW EXECUTE FUNCTION hold()",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let mut holder = watcher(&f).await;
    sqlx::query("SELECT pg_advisory_lock(103)").execute(&mut holder).await.unwrap();
    let (servers, others) = (servers(), vec!["dc9.contoso.com".to_owned()]);
    let change_and_back = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        f.set_directory(&directory(&others, BASE_DN)).await.unwrap();
        f.set_directory(&directory(&servers, BASE_DN)).await.unwrap();
    };
    let release = async {
        // The sign-in, and the change that waits for it.
        until_waiting(&mut watcher(&f).await, 2).await;
        sqlx::query("SELECT pg_advisory_unlock(103)").execute(&mut holder).await.unwrap();
    };
    let (begun, (), ()) = tokio::join!(f.begin_directory(USER_NAME), change_and_back, release);
    let identity = account(DIRECTORY_ID, Some(EMAIL));
    let verified = DirectoryOutcome::Verified(&identity);
    let refused = f.app.finish_directory_sign_in(begun.unwrap(), verified).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    f.finish().await;
}

#[tokio::test]
async fn removing_the_provider_waits_for_linking_being_opened_and_closes_it() {
    let f = Fixture::with_provider().await;
    let mut opening = f.db.pool.begin().await.unwrap();
    let opened = f.owner.open_provider_link_for_all_on(&mut opening, HERE, A_WEEK).await;
    assert_eq!(opened.unwrap().0, [f.user]);
    let removal = async {
        let mut tx = f.db.pool.begin().await.unwrap();
        f.owner.remove_sign_in_provider_on(&mut tx, HERE).await.unwrap();
        tx.commit().await.unwrap();
    };
    let release = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        opening.commit().await.unwrap();
    };
    tokio::join!(removal, release);
    assert_eq!(f.db.count("provider_link_windows").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn linking_is_not_opened_for_a_provider_being_removed() {
    let f = Fixture::with_provider().await;
    let mut removing = f.db.pool.begin().await.unwrap();
    f.owner.remove_sign_in_provider_on(&mut removing, HERE).await.unwrap();
    let opening = async {
        let mut tx = f.db.pool.begin().await.unwrap();
        f.owner.open_provider_link_on(&mut tx, (HERE, f.user), A_WEEK).await
    };
    let release = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        removing.commit().await.unwrap();
    };
    let (opened, ()) = tokio::join!(opening, release);
    assert!(matches!(opened, Err(AuthError::NoSignInProvider)), "{opened:?}");
    f.finish().await;
}

#[tokio::test]
async fn a_code_is_refused_once_its_link_is_gone_even_if_the_user_is_linked_again() {
    let f = Fixture::with_open_link().await;
    let code = f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let mut tx = f.db.pool.begin().await.unwrap();
    f.owner.remove_provider_link_on(&mut tx, (HERE, f.user)).await.unwrap();
    f.owner.open_provider_link_on(&mut tx, (HERE, f.user), A_WEEK).await.unwrap();
    // The user's next link, to another account, as their next sign-in would make it.
    sqlx::query(
        "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
         SELECT tenant_id, user_id, $2, $3, opened_at FROM provider_link_windows \
          WHERE tenant_id = $1",
    )
    .bind(HERE.0)
    .bind(ISSUER)
    .bind(OTHER_SUBJECT)
    .execute(&mut *tx)
    .await
    .unwrap();
    let release = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        tx.commit().await.unwrap();
    };
    let (late, ()) = tokio::join!(f.exchange((code.expose(), VERIFIER)), release);
    assert_eq!(token_refusal(late), TokenRefusal::Unknown);
    assert_eq!(f.db.count("user_sessions").await, 0);
    assert!(f.sign_in_as(&identity(OTHER_SUBJECT, None)).await.is_ok(), "the new link works");
    f.finish().await;
}

#[tokio::test]
async fn a_window_that_ended_while_the_sign_in_waited_links_nobody() {
    let f = Fixture::with_open_link().await;
    let pending = f.come_back().await;
    let account = identity(SUBJECT, Some(EMAIL));
    let mut held = f.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE \"user\" SET enabled = enabled WHERE id = $1")
        .bind(f.user.0)
        .execute(&mut *held)
        .await
        .unwrap();
    let release = async {
        until_waiting(&mut watcher(&f).await, 1).await;
        f.clock.advance(A_WEEK);
        held.rollback().await.unwrap();
    };
    let (late, ()) = tokio::join!(f.app.accept_provider_identity(&pending, &account), release);
    assert!(matches!(late, Err(AuthError::ProviderAccountNotLinked)), "{late:?}");
    assert_eq!(f.db.count("provider_links").await, 0);
    f.finish().await;
}
