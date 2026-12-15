// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's provider, against the migrated database
//! (`migrations/20261225090000_sign_in_providers.sql`, #102): each step of erpcraft-auth's run as
//! the application role, every refusal, who an account at the provider is (never by email alone),
//! two sign-ins racing for one link, and the 12 hours a session started this way has. Built only
//! with `--features postgres-tests`.
//!
//! Time comes from a fake clock the tests move; nothing sleeps. What is turned off, and the last
//! local administrator, are in `local_administrators.rs`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod provider_fixture;

use std::time::Duration;

use erpcraft_auth::{
    AuthError, BeginProviderSignIn, CredentialRefusal, NewSignInProvider, Principal,
    ProviderChange, TokenRefusal,
};

use common::{CHECK_VIOLATION, INSUFFICIENT_PRIVILEGE, OTHER_TENANT, add_other_tenant, sqlstate};
use provider_fixture::{
    CLIENT_STATE, EMAIL, Fixture, HERE, ISSUER, OTHER_EMAIL, OTHER_ISSUER, OTHER_SUBJECT, PORT,
    SUBJECT, VERIFIER, begin, credential_refusal, identity, token_refusal,
};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const TEN_MINUTES: Duration = Duration::from_mins(10);
const A_MINUTE: Duration = Duration::from_mins(1);
const TWELVE_HOURS: Duration = Duration::from_hours(12);

fn is_not_linked<T>(result: &Result<T, AuthError>) -> bool {
    matches!(result, Err(AuthError::ProviderAccountNotLinked))
}

#[tokio::test]
async fn a_tenant_has_no_provider_until_one_is_set() {
    let f = Fixture::new().await;
    assert_eq!(f.app.sign_in_provider(HERE).await.unwrap(), None);
    let set = f.set_provider(ISSUER).await;
    assert_eq!((set.change, set.settings.password_sign_in), (ProviderChange::Set, true));
    assert_eq!(f.app.sign_in_provider(HERE).await.unwrap(), Some(set.settings));
    add_other_tenant(&f.db).await;
    let elsewhere = erpcraft_auth::TenantId(OTHER_TENANT);
    assert_eq!(f.app.sign_in_provider(elsewhere).await.unwrap(), None);
    f.finish().await;
}

#[tokio::test]
async fn a_sign_in_links_the_user_and_starts_their_session() {
    let f = Fixture::with_open_link().await;
    // The email as the provider writes it; users' are kept trimmed and in lower case.
    let account = identity(SUBJECT, Some(" Ana@Example.com"));
    let session = f.sign_in_as(&account).await.unwrap();
    let principal = Principal { tenant_id: HERE, user_id: f.user };
    let found = f.app.authenticate(HERE, session.access_token.expose()).await.unwrap();
    assert_eq!(found, principal);
    let event: (String, Option<i64>, Option<i64>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT event, user_id, actor_user_id, os_user, provider_issuer FROM security_events",
    )
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    let (user, issuer) = (Some(f.user.0), Some(ISSUER.to_owned()));
    assert_eq!(event, ("provider_link_made".to_owned(), user, user, None, issuer));

    // From now on the stable id is enough: no email, and no open window.
    f.clock.advance(provider_fixture::A_WEEK);
    let again = f.sign_in_as(&identity(SUBJECT, None)).await.unwrap();
    assert_eq!(again.user_id, f.user);
    assert_eq!(f.db.count("security_events").await, 1, "the link is made once");
    f.finish().await;
}

#[tokio::test]
async fn a_sign_in_begins_only_with_a_challenge_a_state_and_a_port() {
    let f = Fixture::with_provider().await;
    let long = format!("{CLIENT_STATE}A");
    for refused in [
        BeginProviderSignIn { client_challenge: "", ..begin(PORT) },
        BeginProviderSignIn { client_challenge: &long, ..begin(PORT) },
        BeginProviderSignIn { client_state: "a b", ..begin(PORT) },
        begin(0),
    ] {
        let result = f.app.begin_provider_sign_in(HERE, refused).await;
        assert!(matches!(result, Err(AuthError::InvalidProviderSignIn)), "{result:?}");
    }
    assert_eq!(f.db.count("provider_sign_ins").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn a_state_comes_back_once_with_what_the_client_sent() {
    let f = Fixture::with_provider().await;
    let started = f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    let pending = f.app.take_provider_sign_in(&started.state).await.unwrap();
    assert_eq!((pending.tenant, pending.issuer.as_str()), (HERE, ISSUER));
    assert_eq!((&pending.nonce, &pending.code_verifier), (&started.nonce, &started.code_verifier));
    assert_eq!((pending.client_state.as_str(), pending.return_port), (CLIENT_STATE, PORT));
    assert_eq!(pending.client_challenge, begin(PORT).client_challenge);
    let again = f.app.take_provider_sign_in(&started.state).await;
    assert_eq!(token_refusal(again), TokenRefusal::Unknown);
    f.finish().await;
}

#[tokio::test]
async fn an_unknown_state_and_one_moved_to_another_tenant_are_refused() {
    let f = Fixture::with_provider().await;
    add_other_tenant(&f.db).await;
    let started = f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    let (_, token) = started.state.split_once('.').unwrap();
    let moved = format!("{OTHER_TENANT}.{token}");
    let unknown = format!("{}.kps_{}", HERE.0, "a".repeat(64));
    for state in ["", "nonsense", &unknown, &moved] {
        let refused = f.app.take_provider_sign_in(state).await;
        assert_eq!(token_refusal(refused), TokenRefusal::Unknown, "{state:?}");
    }
    assert!(f.app.take_provider_sign_in(&started.state).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_state_lives_ten_minutes_and_an_expired_one_is_spent_too() {
    let f = Fixture::with_provider().await;
    let in_time = f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    f.clock.advance(TEN_MINUTES - ONE_MICROSECOND);
    assert!(f.app.take_provider_sign_in(&in_time.state).await.is_ok());

    let late = f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    f.clock.advance(TEN_MINUTES);
    let refused = f.app.take_provider_sign_in(&late.state).await;
    assert_eq!(token_refusal(refused), TokenRefusal::Expired);
    let again = f.app.take_provider_sign_in(&late.state).await;
    assert_eq!(token_refusal(again), TokenRefusal::Unknown);
    f.finish().await;
}

#[tokio::test]
async fn sign_ins_nobody_finished_go_with_the_next_one() {
    let f = Fixture::with_open_link().await;
    f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    f.clock.advance(TEN_MINUTES);
    f.code_for(&identity(SUBJECT, None)).await.unwrap();
    assert_eq!(f.db.count("provider_sign_ins").await, 0);
    assert_eq!(f.db.count("provider_sign_in_codes").await, 1);
    f.finish().await;
}

#[tokio::test]
async fn only_hashes_of_the_state_and_the_code_are_stored() {
    let f = Fixture::with_open_link().await;
    let started = f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    let code = f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT row_to_json(p)::text FROM provider_sign_ins AS p \
         UNION ALL SELECT row_to_json(c)::text FROM provider_sign_in_codes AS c",
    )
    .fetch_all(&f.db.pool)
    .await
    .unwrap();
    let (_, state) = started.state.split_once('.').unwrap();
    let written = rows.join("\n");
    assert_eq!(rows.len(), 2);
    assert!(!written.contains(state) && !written.contains(code.expose()));
    f.finish().await;
}

#[tokio::test]
async fn an_account_with_no_open_window_is_not_linked() {
    let f = Fixture::with_provider().await;
    let account = identity(SUBJECT, Some(EMAIL));
    let never_opened = f.code_for(&account).await;
    assert!(is_not_linked(&never_opened), "{never_opened:?}");
    f.open_link(f.user).await;
    f.clock.advance(provider_fixture::A_WEEK);
    let expired = f.code_for(&account).await;
    assert!(is_not_linked(&expired), "{expired:?}");
    assert_eq!(f.db.count("provider_links").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn an_account_with_no_verified_email_or_another_one_is_not_linked() {
    let f = Fixture::with_open_link().await;
    for email in [None, Some("eve@example.com"), Some("not an email"), Some("")] {
        let refused = f.code_for(&identity(SUBJECT, email)).await;
        assert!(is_not_linked(&refused), "{email:?}: {refused:?}");
    }
    for subject in ["", "a\0b", &"a".repeat(256)] {
        let refused = f.code_for(&identity(subject, Some(EMAIL))).await;
        assert!(is_not_linked(&refused), "{refused:?}");
    }
    assert_eq!(f.db.count("provider_links").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn the_users_email_on_another_account_is_refused() {
    let f = Fixture::with_open_link().await;
    f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    // The window is still open, and the email is the user's: they are linked already.
    let refused = f.code_for(&identity(OTHER_SUBJECT, Some(EMAIL))).await;
    assert!(is_not_linked(&refused), "{refused:?}");
    assert_eq!(f.sign_in_as(&identity(SUBJECT, None)).await.unwrap().user_id, f.user);
    f.finish().await;
}

#[tokio::test]
async fn a_linked_account_stays_its_users_when_its_email_becomes_somebody_elses() {
    let f = Fixture::with_open_link().await;
    let ben = f.add_user(OTHER_EMAIL).await;
    f.open_link(ben).await;
    f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let moved = f.sign_in_as(&identity(SUBJECT, Some(OTHER_EMAIL))).await.unwrap();
    assert_eq!(moved.user_id, f.user, "the stable id decides, not the email");
    let bens = f.sign_in_as(&identity(OTHER_SUBJECT, Some(OTHER_EMAIL))).await.unwrap();
    assert_eq!(bens.user_id, ben);
    f.finish().await;
}

#[tokio::test]
async fn of_two_accounts_racing_for_one_user_one_is_linked() {
    let f = Fixture::with_open_link().await;
    let (one, other) = (f.come_back().await, f.come_back().await);
    let (first, second) = (identity(SUBJECT, Some(EMAIL)), identity(OTHER_SUBJECT, Some(EMAIL)));
    let (first, second) = tokio::join!(
        f.app.accept_provider_identity(&one, &first),
        f.app.accept_provider_identity(&other, &second),
    );
    assert_ne!(first.is_ok(), second.is_ok(), "{first:?} {second:?}");
    assert!(is_not_linked(&first) || is_not_linked(&second), "{first:?} {second:?}");
    assert_eq!(f.db.count("provider_links").await, 1);
    f.finish().await;
}

#[tokio::test]
async fn two_sign_ins_of_one_account_racing_for_its_link_both_get_a_code() {
    let f = Fixture::with_open_link().await;
    let (one, other) = (f.come_back().await, f.come_back().await);
    let account = identity(SUBJECT, Some(EMAIL));
    let (first, second) = tokio::join!(
        f.app.accept_provider_identity(&one, &account),
        f.app.accept_provider_identity(&other, &account),
    );
    assert!(first.is_ok() && second.is_ok(), "{first:?} {second:?}");
    assert_eq!(f.db.count("provider_links").await, 1);
    assert_eq!(f.db.count("security_events").await, 1);
    f.finish().await;
}

#[tokio::test]
async fn a_disabled_user_gets_neither_a_link_nor_a_code_nor_a_session() {
    let f = Fixture::with_open_link().await;
    let account = identity(SUBJECT, Some(EMAIL));
    f.owner.disable_user(HERE, f.user).await.unwrap();
    let refused = f.code_for(&account).await;
    assert_eq!(credential_refusal(refused), CredentialRefusal::UserDisabled);
    assert_eq!(f.db.count("provider_links").await, 0);

    f.owner.enable_user(HERE, f.user).await.unwrap();
    let code = f.code_for(&account).await.unwrap();
    f.owner.disable_user(HERE, f.user).await.unwrap();
    let late = f.exchange((code.expose(), VERIFIER)).await;
    assert_eq!(token_refusal(late), TokenRefusal::UserDisabled);
    f.finish().await;
}

#[tokio::test]
async fn an_issuer_that_is_no_longer_the_tenants_is_refused() {
    let f = Fixture::with_open_link().await;
    let account = identity(SUBJECT, Some(EMAIL));
    f.sign_in_as(&account).await.unwrap();
    let pending = f.come_back().await;
    let set = f.set_provider(OTHER_ISSUER).await;
    assert_eq!((set.change, set.unlinked), (ProviderChange::Changed, vec![f.user]));
    let refused = f.app.accept_provider_identity(&pending, &account).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    f.finish().await;
}

#[tokio::test]
async fn an_identity_from_another_issuer_than_the_one_asked_is_refused() {
    let f = Fixture::with_open_link().await;
    let pending = f.come_back().await;
    let mut account = identity(SUBJECT, Some(EMAIL));
    account.issuer = OTHER_ISSUER.to_owned();
    let refused = f.app.accept_provider_identity(&pending, &account).await;
    assert!(matches!(refused, Err(AuthError::NoSignInProvider)), "{refused:?}");
    f.finish().await;
}

#[tokio::test]
async fn a_code_works_once() {
    let f = Fixture::with_open_link().await;
    let code = f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    assert!(f.exchange((code.expose(), VERIFIER)).await.is_ok());
    let again = f.exchange((code.expose(), VERIFIER)).await;
    assert_eq!(token_refusal(again), TokenRefusal::Unknown);
    f.finish().await;
}

#[tokio::test]
async fn a_wrong_verifier_spends_the_code() {
    let f = Fixture::with_open_link().await;
    let code = f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let wrong = f.exchange((code.expose(), CLIENT_STATE)).await;
    assert_eq!(token_refusal(wrong), TokenRefusal::Unknown);
    let right = f.exchange((code.expose(), VERIFIER)).await;
    assert_eq!(token_refusal(right), TokenRefusal::Unknown);
    assert_eq!(f.db.count("user_sessions").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn a_code_lives_a_minute() {
    let f = Fixture::with_open_link().await;
    let in_time = f.code_for(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    f.clock.advance(A_MINUTE - ONE_MICROSECOND);
    assert!(f.exchange((in_time.expose(), VERIFIER)).await.is_ok());
    let late = f.code_for(&identity(SUBJECT, None)).await.unwrap();
    f.clock.advance(A_MINUTE);
    let refused = f.exchange((late.expose(), VERIFIER)).await;
    assert_eq!(token_refusal(refused), TokenRefusal::Expired);
    f.finish().await;
}

#[tokio::test]
async fn a_link_removed_before_the_exchange_starts_no_session_and_ends_those_there_were() {
    let f = Fixture::with_open_link().await;
    let session = f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let by_password = f.sign_in_with_password(EMAIL).await.unwrap();
    let pending = f.come_back().await;
    let code = f.app.accept_provider_identity(&pending, &identity(SUBJECT, None)).await.unwrap();
    let mut tx = f.db.pool.begin().await.unwrap();
    let removed = f.owner.remove_provider_link_on(&mut tx, (HERE, f.user)).await.unwrap();
    tx.commit().await.unwrap();
    assert!(removed.had_link && removed.had_window);
    let late = f.exchange((code.expose(), VERIFIER)).await;
    assert_eq!(token_refusal(late), TokenRefusal::Unknown, "the code went with the link");
    let ended = f.app.authenticate(HERE, session.access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    assert!(f.app.authenticate(HERE, by_password.access_token.expose()).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_session_ends_twelve_hours_after_it_started_however_often_it_is_refreshed() {
    let f = Fixture::with_open_link().await;
    let mut session = f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let end = session.refresh_expires_at;
    // Every 10 minutes for 11 hours and 50 minutes: each refresh in time, none past the end.
    for _ in 0..71 {
        f.clock.advance(TEN_MINUTES);
        session = f.app.refresh(HERE, session.refresh_token.expose()).await.unwrap();
        assert_eq!(session.refresh_expires_at, end);
        assert!(session.access_expires_at <= end);
    }
    assert_eq!(session.access_expires_at, end, "the last access token is cut short");
    f.clock.advance(TEN_MINUTES - ONE_MICROSECOND);
    assert!(f.app.authenticate(HERE, session.access_token.expose()).await.is_ok());
    f.clock.advance(ONE_MICROSECOND);
    let access = f.app.authenticate(HERE, session.access_token.expose()).await;
    assert_eq!(token_refusal(access), TokenRefusal::Expired);
    let refresh = f.app.refresh(HERE, session.refresh_token.expose()).await;
    assert_eq!(token_refusal(refresh), TokenRefusal::Expired);
    f.finish().await;
}

#[tokio::test]
async fn a_password_session_has_no_such_end() {
    let f = Fixture::with_provider().await;
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    f.clock.advance(TWELVE_HOURS);
    assert!(f.app.refresh(HERE, session.refresh_token.expose()).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn a_removed_provider_takes_its_links_and_sessions_with_it() {
    let f = Fixture::with_open_link().await;
    let session = f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    f.app.begin_provider_sign_in(HERE, begin(PORT)).await.unwrap();
    let mut tx = f.db.pool.begin().await.unwrap();
    let removed = f.owner.remove_sign_in_provider_on(&mut tx, HERE).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((removed.issuer.as_str(), removed.unlinked), (ISSUER, vec![f.user]));
    let ended = f.app.authenticate(HERE, session.access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    for table in ["provider_links", "provider_link_windows", "provider_sign_ins"] {
        assert_eq!(f.db.count(table).await, 0, "{table}");
    }
    f.finish().await;
}

#[tokio::test]
async fn another_client_id_secret_name_or_label_keeps_the_links() {
    let f = Fixture::with_open_link().await;
    f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let new = NewSignInProvider {
        issuer: ISSUER,
        client_id: "erpcraft-2",
        secret_name: "acme-2",
        label: None,
    };
    let mut tx = f.db.pool.begin().await.unwrap();
    let set = f.owner.set_sign_in_provider_on(&mut tx, (HERE, &new)).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!((set.change, set.unlinked.len()), (ProviderChange::Changed, 0));
    assert_eq!(set.settings.label, "Acme account", "a label left out stays");
    assert!(f.sign_in_as(&identity(SUBJECT, None)).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn the_application_role_may_sign_in_but_write_no_setting_and_change_no_link() {
    let f = Fixture::with_open_link().await;
    f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let mut app = f.db.connect_as_app().await;
    for statement in [
        "INSERT INTO sign_in_providers \
           (tenant_id, issuer, client_id, secret_name, label, subject_claim) \
         VALUES (1, 'https://evil.example', 'a', 'a', 'a', 'sub')",
        "UPDATE sign_in_providers SET issuer = 'https://evil.example'",
        "UPDATE sign_in_providers SET password_sign_in = password_sign_in",
        "DELETE FROM sign_in_providers",
        "SELECT FROM sign_in_providers FOR UPDATE",
        "INSERT INTO local_administrators (tenant_id, user_id, added_at) VALUES (1, 1, now())",
        "DELETE FROM local_administrators",
        "INSERT INTO provider_link_windows (tenant_id, user_id, opened_at, expires_at) \
         VALUES (1, 1, now(), now() + interval '1 day')",
        "UPDATE provider_link_windows SET expires_at = expires_at + interval '1 day'",
        "UPDATE provider_links SET subject = 'another'",
        "DELETE FROM provider_links",
        "UPDATE user_sessions SET ends_at = ends_at + interval '1 day'",
        "INSERT INTO security_events \
           (tenant_id, event, user_id, system_actor, os_user, provider_issuer) \
         VALUES (1, 'provider_set', NULL, 'erpcraft_admin', 'ana', 'https://id.example')",
        "SELECT tenant_has_local_administrator(1)",
    ] {
        let refused = sqlx::query(statement).execute(&mut app).await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    drop(app);
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_a_link_with_no_open_window_or_to_another_issuer() {
    let f = Fixture::with_open_link().await;
    let insert = "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
         SELECT w.tenant_id, w.user_id, $1, 'account-1', w.opened_at + $2 * interval '1 day' \
           FROM provider_link_windows AS w";
    let mut app = f.db.connect_as_app().await;
    for (issuer, days) in [(OTHER_ISSUER, 1), (ISSUER, 7)] {
        let refused = sqlx::query(insert).bind(issuer).bind(days).execute(&mut app).await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{issuer} after {days} days");
    }
    let in_time = sqlx::query(insert).bind(ISSUER).bind(6).execute(&mut app).await;
    assert_eq!(in_time.unwrap().rows_affected(), 1);
    drop(app);
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_settings_and_sessions_out_of_shape() {
    let f = Fixture::with_provider().await;
    for statement in [
        "UPDATE sign_in_providers SET issuer = 'http://id.example'",
        "UPDATE sign_in_providers SET issuer = 'https://id.example?tenant=1'",
        "UPDATE sign_in_providers SET issuer = 'https://ana@id.example'",
        "UPDATE sign_in_providers SET secret_name = 'The Secret'",
        "UPDATE sign_in_providers SET label = ' Acme'",
        "UPDATE sign_in_providers SET subject_claim = 'upn'",
        // A provider's session with no end, one that ends late, and a password's with an end.
        "INSERT INTO user_sessions \
           (tenant_id, user_id, client_address, created_at, expires_at, started_with) \
         SELECT tenant_id, id, '192.0.2.1', now(), now() + interval '1 hour', 'provider' \
           FROM \"user\"",
        "INSERT INTO user_sessions \
           (tenant_id, user_id, client_address, created_at, expires_at, started_with, ends_at) \
         SELECT tenant_id, id, '192.0.2.1', now(), now() + interval '1 hour', 'provider', \
                now() + interval '13 hours' FROM \"user\"",
        "INSERT INTO user_sessions \
           (tenant_id, user_id, client_address, created_at, expires_at, ends_at) \
         SELECT tenant_id, id, '192.0.2.1', now(), now() + interval '1 hour', \
                now() + interval '2 hours' FROM \"user\"",
    ] {
        let refused = sqlx::query(statement).execute(&f.db.pool).await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    f.finish().await;
}

#[tokio::test]
async fn an_event_names_the_user_the_issuer_and_the_actor_its_kind_has() {
    let f = Fixture::new().await;
    for (event, user, actor, os_user, issuer) in [
        // About the whole tenant, so about no user; and the other way round.
        ("provider_set", Some(7_i64), None::<i64>, Some("ana"), Some(ISSUER)),
        ("password_sign_in_off", Some(7), None, Some("ana"), None),
        ("local_admin_added", None, None, Some("ana"), None),
        ("password_reset", None, None, Some("ana"), None),
        // An issuer missing, or one that says nothing.
        ("provider_changed", None, None, Some("ana"), None),
        ("provider_link_opened", Some(7), None, Some("ana"), Some(ISSUER)),
        // A user's where only an operator acts, and an operator's where only the user does.
        ("provider_link_removed", Some(7), Some(3), None, None),
        ("password_sign_in_on", None, Some(3), None, None),
        ("provider_link_made", Some(7), Some(3), None, Some(ISSUER)),
        ("provider_link_made", Some(7), None, Some("ana"), Some(ISSUER)),
    ] {
        let refused = sqlx::query(
            "INSERT INTO security_events \
               (tenant_id, event, user_id, actor_user_id, system_actor, os_user, provider_issuer) \
             VALUES (1, $1, $2::bigint, $3::bigint, \
                     CASE WHEN $4::text IS NOT NULL THEN 'erpcraft_admin' END, $4, $5)",
        )
        .bind(event)
        .bind(user)
        .bind(actor)
        .bind(os_user)
        .bind(issuer)
        .execute(&f.db.pool)
        .await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{event}");
    }
    f.finish().await;
}
