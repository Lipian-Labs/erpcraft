// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through a tenant's directory, against the migrated database
//! (`migrations/20261226090000_sign_in_directories.sql`, #103): erpcraft-auth's two steps run as
//! the application role, with what the directory answered given by the test. Who an account is
//! (its link, never its email alone), the limits while the directory is asked (also under parallel
//! guesses, and shared with signing in with a password), a directory that is down locking nobody
//! out, a directory changed while it was asked, and a refresh that stops for the server to ask the
//! directory. Built only with `--features postgres-tests`.
//!
//! Time comes from a fake clock the tests move; nothing sleeps.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use erpcraft_auth::clock::Clock as _;
use erpcraft_auth::limits::{ACCOUNT_MAX_FAILURES, ADDRESS_MAX_FAILURES};
use erpcraft_auth::{
    AccountAt, AuthError, CredentialRefusal, DirectoryKind, DirectoryOutcome, NewSignInDirectory,
    Principal, RefreshStep, SecondFactor, SignInProviderSettings, TokenRefusal,
};

use directory_fixture::{
    BASE_DN, DIRECTORY_ID, DIRECTORY_ISSUER, OTHER_DIRECTORY_ID, USER_NAME, account, directory,
    servers,
};
use provider_fixture::{
    A_WEEK, EMAIL, Fixture, HERE, ISSUER, OTHER_EMAIL, SUBJECT, credential_refusal, identity,
    token_refusal,
};

const A_MINUTE: Duration = Duration::from_mins(1);
const TWELVE_HOURS: Duration = Duration::from_hours(12);

fn is_locked<T>(result: &Result<T, AuthError>) -> bool {
    matches!(result, Err(AuthError::AccountLocked { .. }))
}

fn is_not_linked<T>(result: &Result<T, AuthError>) -> bool {
    matches!(result, Err(AuthError::ProviderAccountNotLinked))
}

/// Another client address of the documentation range.
fn address(last: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(198, 51, 100, last))
}

#[tokio::test]
async fn a_right_password_links_the_user_and_starts_a_session_of_twelve_hours() {
    let f = Fixture::with_open_directory_link().await;
    let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await;
    let session = session.unwrap();
    let principal = Principal { tenant_id: HERE, user_id: f.user };
    let found = f.app.authenticate(HERE, session.access_token.expose()).await.unwrap();
    assert_eq!(found, principal);
    let link: (String, String) =
        sqlx::query_as("SELECT issuer::text, subject::text FROM provider_links")
            .fetch_one(&f.db.pool)
            .await
            .unwrap();
    assert_eq!(link, (DIRECTORY_ISSUER.to_owned(), DIRECTORY_ID.to_owned()));
    let ends: (String, bool) = sqlx::query_as(
        "SELECT started_with::text, ends_at - created_at = interval '12 hours' FROM user_sessions",
    )
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(ends, ("provider".to_owned(), true));
    assert_eq!(f.attempts().await, vec![(Some(USER_NAME.to_owned()), "succeeded".to_owned())]);
    assert_eq!(f.db.count("directory_sign_ins").await, 0, "nothing is left under way");
    // From now on the stable id is enough: no email, and no open window.
    f.clock.advance(provider_fixture::A_WEEK);
    assert_eq!(f.directory_sign_in_as(&account(DIRECTORY_ID, None)).await.unwrap().user_id, f.user);
    f.finish().await;
}

#[tokio::test]
async fn a_refusal_is_a_failure_that_reads_like_a_wrong_password() {
    let f = Fixture::with_directory().await;
    let refused = f.directory_sign_in(USER_NAME, DirectoryOutcome::Refused).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::DirectoryRefused);
    assert_eq!(f.attempts().await, vec![(Some(USER_NAME.to_owned()), "failed".to_owned())]);
    assert_eq!(f.db.count("directory_sign_ins").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn a_directory_that_is_down_records_nothing_and_locks_nobody_out() {
    let f = Fixture::with_open_directory_link().await;
    for _ in 0..ACCOUNT_MAX_FAILURES.saturating_mul(2) {
        let down = f.directory_sign_in(USER_NAME, DirectoryOutcome::Unavailable).await;
        assert!(matches!(down, Err(AuthError::DirectoryUnavailable)), "{down:?}");
    }
    assert!(f.attempts().await.is_empty());
    assert!(f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_name_no_directory_could_have_is_refused_without_asking() {
    let f = Fixture::with_directory().await;
    for name in ["", "  ", "ACME\\", "ana\nbob"] {
        let refused = f.begin_directory(name).await;
        assert_eq!(credential_refusal(refused), CredentialRefusal::UnusableName, "{name:?}");
    }
    assert_eq!(f.db.count("directory_sign_ins").await, 0);
    let recorded = f.attempts().await;
    assert!(recorded.iter().all(|(email, outcome)| email.is_none() && outcome == "failed"));
    f.finish().await;
}

#[tokio::test]
async fn a_tenant_without_a_directory_begins_nothing() {
    let f = Fixture::with_provider().await;
    let refused = f.begin_directory(USER_NAME).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    let none = Fixture::new().await;
    let refused = none.begin_directory(USER_NAME).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert!(f.attempts().await.is_empty() && none.attempts().await.is_empty());
    none.finish().await;
    f.finish().await;
}

#[tokio::test]
async fn five_failures_lock_the_name_however_it_is_typed() {
    let f = Fixture::with_open_directory_link().await;
    for typed in ["ana", "ACME\\ana", " Ana ", "acme\\ANA", "ana"] {
        let refused = f.directory_sign_in(typed, DirectoryOutcome::Refused).await;
        assert_eq!(credential_refusal(refused), CredentialRefusal::DirectoryRefused);
    }
    let locked = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await;
    assert!(is_locked(&locked), "{locked:?}");
    assert_eq!(f.db.count("directory_sign_ins").await, 0, "a refusal asks nothing");
    f.finish().await;
}

#[tokio::test]
async fn sign_ins_under_way_count_as_failures_until_they_finish() {
    let f = Fixture::with_directory().await;
    let mut under_way = Vec::new();
    for _ in 0..ACCOUNT_MAX_FAILURES {
        under_way.push(f.begin_directory(USER_NAME).await.unwrap());
    }
    let locked = f.begin_directory(USER_NAME).await;
    // They stop counting after a minute, so that is when to try again.
    let a_minute_on = f.clock.now().checked_add(A_MINUTE).unwrap();
    assert!(
        matches!(locked, Err(AuthError::AccountLocked { retry_at }) if retry_at == a_minute_on),
        "{locked:?}"
    );
    // One answered as down counts no more.
    let first = under_way.pop().unwrap();
    let unavailable = DirectoryOutcome::Unavailable;
    let down = f.app.finish_directory_sign_in(first, unavailable, SecondFactor::NONE).await;
    assert!(matches!(down, Err(AuthError::DirectoryUnavailable)));
    assert!(f.begin_directory(USER_NAME).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn parallel_guesses_cannot_pass_the_limit_while_the_directory_is_asked() {
    let f = Fixture::with_directory().await;
    let guess = || f.begin_directory(USER_NAME);
    let (a, b, c, d, e, g, h, i) =
        tokio::join!(guess(), guess(), guess(), guess(), guess(), guess(), guess(), guess());
    let begun = [a, b, c, d, e, g, h, i];
    let passed = begun.iter().filter(|result| result.is_ok()).count();
    assert_eq!(passed, usize::try_from(ACCOUNT_MAX_FAILURES).unwrap(), "{begun:?}");
    assert!(begun.iter().filter(|result| result.is_err()).all(is_locked));
    assert_eq!(f.db.count("directory_sign_ins").await, i64::from(ACCOUNT_MAX_FAILURES));
    f.finish().await;
}

#[tokio::test]
async fn parallel_guesses_at_many_names_cannot_pass_the_limit_of_their_address() {
    let f = Fixture::with_directory().await;
    for guessed in 1..ADDRESS_MAX_FAILURES {
        f.begin_directory(&format!("guess{guessed}")).await.unwrap();
    }
    // Each insert now takes a while, so without the address's lock both would count before either
    // is there.
    sqlx::raw_sql(
        "CREATE FUNCTION slow_insert() RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN PERFORM pg_sleep(0.3); RETURN NEW; END $$; \
         CREATE TRIGGER slow_insert BEFORE INSERT ON directory_sign_ins \
             FOR EACH ROW EXECUTE FUNCTION slow_insert()",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    // Room for one more: the second waits for the first, then counts it.
    let (one, other) = tokio::join!(f.begin_directory("bob"), f.begin_directory("cy"));
    assert_eq!([&one, &other].iter().filter(|begun| begun.is_ok()).count(), 1, "{one:?} {other:?}");
    let a_minute_on = f.clock.now().checked_add(A_MINUTE).unwrap();
    let refused = [one, other].into_iter().find_map(Result::err).unwrap();
    assert!(
        matches!(refused, AuthError::RateLimited { retry_at } if retry_at == a_minute_on),
        "{refused:?}"
    );
    f.finish().await;
}

#[tokio::test]
async fn a_directory_changed_and_changed_back_while_it_was_asked_starts_no_session() {
    let f = Fixture::with_open_directory_link().await;
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    let servers = directory_fixture::servers();
    let other_servers = vec!["dc9.contoso.com".to_owned()];
    f.set_directory(&directory(&other_servers, BASE_DN)).await.unwrap();
    f.set_directory(&directory(&servers, BASE_DN)).await.unwrap();
    let identity = account(DIRECTORY_ID, Some(EMAIL));
    let verified = DirectoryOutcome::Verified(&identity);
    let refused = f.app.finish_directory_sign_in(attempt, verified, SecondFactor::NONE).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert_eq!(f.db.count("provider_links").await, 0);
    // Nor does an account that goes with no user count as a failure then.
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    f.set_directory(&directory(&other_servers, BASE_DN)).await.unwrap();
    let nobody = account(OTHER_DIRECTORY_ID, None);
    let as_nobody = DirectoryOutcome::Verified(&nobody);
    let refused = f.app.finish_directory_sign_in(attempt, as_nobody, SecondFactor::NONE);
    let refused = refused.await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert_eq!(f.db.count("sign_in_attempts").await, 0);
    f.set_directory(&directory(&servers, BASE_DN)).await.unwrap();
    // Another label asks the same directory: a sign-in under way goes on.
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    let relabelled =
        erpcraft_auth::NewSignInDirectory { label: Some("Work"), ..directory(&servers, BASE_DN) };
    f.set_directory(&relabelled).await.unwrap();
    f.app.finish_directory_sign_in(attempt, verified, SecondFactor::NONE).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn a_sign_in_never_finished_counts_for_a_minute_and_is_then_removed() {
    let f = Fixture::with_directory().await;
    for _ in 0..ACCOUNT_MAX_FAILURES {
        f.begin_directory(USER_NAME).await.unwrap();
    }
    f.clock.advance(A_MINUTE);
    assert!(f.begin_directory(USER_NAME).await.is_ok());
    assert_eq!(f.db.count("directory_sign_ins").await, 1, "only the new one is left");
    f.finish().await;
}

#[tokio::test]
async fn the_directory_and_passwords_share_one_limit_per_name() {
    let f = Fixture::with_directory().await;
    // An Active Directory user principal name is the user's email here.
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let refused = f.directory_sign_in(" ANA@example.com", DirectoryOutcome::Refused).await;
        assert!(matches!(refused, Err(AuthError::InvalidCredentials(_))), "{refused:?}");
    }
    let by_password = f.sign_in_with_password(EMAIL).await;
    assert!(is_locked(&by_password), "{by_password:?}");
    // And the other way round: guesses under way at the directory hold back password guesses.
    f.clock.advance(Duration::from_mins(15));
    f.add_user(OTHER_EMAIL).await;
    for _ in 0..ACCOUNT_MAX_FAILURES {
        f.begin_directory(OTHER_EMAIL).await.unwrap();
    }
    let held_back = f.sign_in_with_password(OTHER_EMAIL).await;
    assert!(is_locked(&held_back), "{held_back:?}");
    f.finish().await;
}

#[tokio::test]
async fn one_address_guessing_many_names_is_held_back() {
    let f = Fixture::with_directory().await;
    for n in 0..ADDRESS_MAX_FAILURES {
        let name = format!("guess-{n}");
        let attempt = f.begin_directory_from(&name, address(7)).await.unwrap();
        let no = DirectoryOutcome::Refused;
        let refused = f.app.finish_directory_sign_in(attempt, no, SecondFactor::NONE).await;
        assert!(matches!(refused, Err(AuthError::InvalidCredentials(_))));
    }
    let held_back = f.begin_directory_from("one-more", address(7)).await;
    assert!(matches!(held_back, Err(AuthError::RateLimited { .. })), "{held_back:?}");
    assert!(f.begin_directory_from("one-more", address(8)).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_right_password_with_no_user_is_a_failure_and_cannot_be_tried_without_end() {
    let f = Fixture::with_directory().await;
    // No window is open, so the account goes with nobody.
    let nobody = account(DIRECTORY_ID, Some(EMAIL));
    for _ in 0..ACCOUNT_MAX_FAILURES {
        let refused = f.directory_sign_in_as(&nobody).await;
        assert!(is_not_linked(&refused), "{refused:?}");
    }
    let locked = f.directory_sign_in_as(&nobody).await;
    assert!(is_locked(&locked), "{locked:?}");
    assert_eq!(f.db.count("provider_links").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn an_account_whose_email_is_a_linked_users_is_not_matched() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    // The user's email moved to another account at the directory: it opens nothing.
    let moved = f.directory_sign_in_as(&account(OTHER_DIRECTORY_ID, Some(EMAIL))).await;
    assert!(is_not_linked(&moved), "{moved:?}");
    // And the linked account stays the user's whatever email it has now.
    let ben = f.add_user(OTHER_EMAIL).await;
    f.open_link(ben).await;
    let stays = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(OTHER_EMAIL))).await;
    assert_eq!(stays.unwrap().user_id, f.user);
    f.finish().await;
}

#[tokio::test]
async fn a_disabled_user_is_refused_as_a_wrong_password_and_counted() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    f.owner.disable_user(HERE, f.user).await.unwrap();
    let refused = f.directory_sign_in_as(&account(DIRECTORY_ID, None)).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::UserDisabled);
    let last = f.attempts().await.pop().unwrap();
    assert_eq!(last, (Some(USER_NAME.to_owned()), "failed".to_owned()));
    f.finish().await;
}

#[tokio::test]
async fn a_directory_changed_while_it_was_asked_starts_no_session() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let servers = directory_fixture::servers();
    let other_servers = vec!["rogue.contoso.com".to_owned()];
    for changed in [
        directory(&other_servers, BASE_DN),
        erpcraft_auth::NewSignInDirectory {
            bind_dn: "CN=other,DC=Contoso,DC=com",
            ..directory(&servers, BASE_DN)
        },
        erpcraft_auth::NewSignInDirectory {
            ca_name: Some("other-ca"),
            ..directory(&servers, BASE_DN)
        },
    ] {
        let attempt = f.begin_directory(USER_NAME).await.unwrap();
        f.set_directory(&changed).await.unwrap();
        let identity = account(DIRECTORY_ID, None);
        let verified = DirectoryOutcome::Verified(&identity);
        let refused = f.app.finish_directory_sign_in(attempt, verified, SecondFactor::NONE).await;
        assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
        f.set_directory(&directory(&servers, BASE_DN)).await.unwrap();
    }
    assert_eq!(f.db.count("user_sessions").await, 1, "only the first sign-in's");
    assert_eq!(f.db.count("directory_sign_ins").await, 0);
    let failures = f.attempts().await.iter().filter(|(_, outcome)| outcome == "failed").count();
    assert_eq!(failures, 0, "an administrator's change is nobody's guess");
    f.finish().await;
}

#[tokio::test]
async fn a_directory_changed_while_it_was_asked_links_nobody() {
    let f = Fixture::with_open_directory_link().await;
    let attempt = f.begin_directory(USER_NAME).await.unwrap();
    let other_servers = vec!["dc9.contoso.com".to_owned()];
    f.set_directory(&directory(&other_servers, BASE_DN)).await.unwrap();
    let identity = account(DIRECTORY_ID, Some(EMAIL));
    let verified = DirectoryOutcome::Verified(&identity);
    let refused = f.app.finish_directory_sign_in(attempt, verified, SecondFactor::NONE).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert_eq!(f.db.count("provider_links").await, 0, "the old servers' word links nobody");
    assert_eq!(f.db.count("directory_sign_ins").await, 0);
    // Asked again, the directory there is now links them: the window is still open.
    f.directory_sign_in_as(&identity).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn an_identity_under_another_issuer_is_refused() {
    let f = Fixture::with_open_directory_link().await;
    let mut elsewhere = account(DIRECTORY_ID, Some(EMAIL));
    elsewhere.issuer = "ldap:dc=acme,dc=com".to_owned();
    let refused = f.directory_sign_in_as(&elsewhere).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    // Nor can an OpenID Connect identity sign in through the directory's step.
    let refused = f.directory_sign_in_as(&identity(SUBJECT, Some(EMAIL))).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert_eq!(identity(SUBJECT, None).issuer, ISSUER);
    f.finish().await;
}

#[tokio::test]
async fn a_refresh_of_a_directory_session_stops_for_the_directory() {
    let f = Fixture::with_open_directory_link().await;
    let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let token = session.refresh_token.expose();
    let step = f.app.refresh_unless_directory(HERE, token).await.unwrap();
    let RefreshStep::AskDirectory(asked) = step else { panic!("refreshed: {step:?}") };
    assert_eq!((asked.subject.as_str(), asked.issuer.as_str()), (DIRECTORY_ID, DIRECTORY_ISSUER));
    assert_eq!(asked.tenant(), HERE);
    // Nothing was spent: the directory said yes, and the token refreshes.
    let refreshed = f.app.refresh(HERE, token).await.unwrap();
    assert!(refreshed.refresh_expires_at <= session.refresh_expires_at);
    // The directory said the account ended: the session goes.
    let next = refreshed.refresh_token.expose();
    let RefreshStep::AskDirectory(asked) =
        f.app.refresh_unless_directory(HERE, next).await.unwrap()
    else {
        panic!("refreshed")
    };
    f.app.end_directory_session(asked).await.unwrap();
    let ended = f.app.refresh(HERE, next).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    let access = f.app.authenticate(HERE, refreshed.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Revoked);
    f.finish().await;
}

#[tokio::test]
async fn other_sessions_refresh_in_one_step_and_refused_tokens_are_refused_first() {
    let f = Fixture::with_open_directory_link().await;
    // A local administrator's password session in a directory tenant.
    let by_password = f.sign_in_with_password(EMAIL).await.unwrap();
    let step = f.app.refresh_unless_directory(HERE, by_password.refresh_token.expose()).await;
    assert!(matches!(step, Ok(RefreshStep::Refreshed(_))), "{step:?}");
    // A spent token is refused, and revokes its session, before any directory is asked.
    let spent = f.app.refresh_unless_directory(HERE, by_password.refresh_token.expose()).await;
    assert_eq!(token_refusal(spent), TokenRefusal::Reused);
    let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    f.clock.advance(TWELVE_HOURS.saturating_add(A_MINUTE));
    let late = f.app.refresh_unless_directory(HERE, session.refresh_token.expose()).await;
    assert_eq!(token_refusal(late), TokenRefusal::Expired);
    let unknown = f.app.refresh_unless_directory(HERE, "krt_nonsense").await;
    assert_eq!(token_refusal(unknown), TokenRefusal::Unknown);
    f.finish().await;
}

#[tokio::test]
async fn a_sign_in_under_way_keeps_the_key_and_not_what_was_typed() {
    let f = Fixture::with_directory().await;
    f.begin_directory("ACME\\Ana").await.unwrap();
    let row: String =
        sqlx::query_scalar("SELECT row_to_json(d)::text FROM directory_sign_ins AS d")
            .fetch_one(&f.db.pool)
            .await
            .unwrap();
    assert!(row.contains("\"user_name\":\"ana\""), "{row}");
    assert!(!row.contains("ACME"), "the key, not what was typed: {row}");
    f.finish().await;
}

/// Opens linking for the fixture's user, for the account [`DIRECTORY_ID`] alone.
async fn open_for_her_account(f: &Fixture) {
    let provider = f.owner.sign_in_provider(HERE).await.unwrap().expect("the directory");
    open_at(f, &provider).await.expect("open linking for her account");
}

/// The same, her account looked up with `provider`.
async fn open_at(f: &Fixture, provider: &SignInProviderSettings) -> Result<(), AuthError> {
    let mut tx = f.owner_tx().await;
    let target = (HERE, f.user, AccountAt { provider, subject: DIRECTORY_ID });
    f.owner.open_provider_link_for_account_on(&mut tx, target, A_WEEK).await?;
    tx.commit().await.unwrap();
    Ok(())
}

#[tokio::test]
async fn an_account_looked_up_before_the_directory_changed_opens_nothing() {
    let f = Fixture::with_directory().await;
    let before = f.owner.sign_in_provider(HERE).await.unwrap().expect("the directory");
    // The same base, so the issuer stays; another kind, whose ids are not the old one's.
    let servers = servers();
    let other_kind =
        NewSignInDirectory { kind: DirectoryKind::OpenLdap, ..directory(&servers, BASE_DN) };
    f.set_directory(&other_kind).await.unwrap();
    let refused = open_at(&f, &before).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    assert_eq!(f.db.count("provider_link_windows").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn a_window_for_one_account_links_no_other_with_the_same_mail() {
    let f = Fixture::with_directory().await;
    open_for_her_account(&f).await;
    let taken = f.directory_sign_in_as(&account(OTHER_DIRECTORY_ID, Some(EMAIL))).await;
    assert!(is_not_linked(&taken), "{taken:?}");
    // Postgres refuses it too, whatever the program asks.
    let insert = "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
         SELECT w.tenant_id, w.user_id, $1, $2, w.opened_at FROM provider_link_windows AS w";
    let forced = sqlx::query(insert).bind(DIRECTORY_ISSUER).bind(OTHER_DIRECTORY_ID);
    assert!(forced.execute(&f.db.pool).await.is_err());
    assert!(f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn opening_for_everybody_keeps_the_account_a_window_is_for() {
    let f = Fixture::with_directory().await;
    open_for_her_account(&f).await;
    let mut tx = f.owner_tx().await;
    f.owner.open_provider_link_for_all_on(&mut tx, HERE, A_WEEK).await.unwrap();
    tx.commit().await.unwrap();
    let taken = f.directory_sign_in_as(&account(OTHER_DIRECTORY_ID, Some(EMAIL))).await;
    assert!(is_not_linked(&taken), "{taken:?}");
    // Opened again for her with no account named, it is for any.
    f.open_link(f.user).await;
    assert!(f.directory_sign_in_as(&account(OTHER_DIRECTORY_ID, Some(EMAIL))).await.is_ok());
    f.finish().await;
}
