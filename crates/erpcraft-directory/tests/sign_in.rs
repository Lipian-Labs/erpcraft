// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in at the fake directory: a right password, and everything an attacker could try,
//! as somebody not signed in, as a person with a directory account, or on the network.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod support;

use erpcraft_directory::{
    Credentials, DirectoryAccount, DirectoryError, Problem, Refusal, Security, Step,
};
use erpcraft_secrets::Secret;

use common::{FakeDirectory, FakeEntry, FakeKind, FakeState, untrusted_ca_pem};
use support::{ANA_ID, ANA_PASSWORD, BO_ID, access, client, directory, impatient_client};

/// A fake of `kind` with Ana in it.
async fn fake_with_ana(kind: FakeKind) -> FakeDirectory {
    let fake = FakeDirectory::start(kind).await;
    fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    fake
}

/// Signs `user_name` in with `password` at `fake`, trusting its CA.
async fn sign_in(
    fake: &FakeDirectory,
    (kind, security): (FakeKind, Security),
    (user_name, password): (&str, &str),
) -> Result<DirectoryAccount, DirectoryError> {
    let directory = directory(kind, security, vec![fake.server()]);
    let password = Secret::new(password.to_owned());
    let credentials = Credentials { user_name, password: &password };
    client().sign_in(&directory, &access(fake.ca_pem()), credentials).await
}

fn refusal(result: Result<DirectoryAccount, DirectoryError>) -> Refusal {
    match result {
        Err(DirectoryError::Refused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The problems of a `Misconfigured` error.
fn misconfigured(result: Result<DirectoryAccount, DirectoryError>) -> Vec<Problem> {
    match result {
        Err(DirectoryError::Misconfigured(failures)) => {
            failures.0.into_iter().map(|failure| failure.problem).collect()
        }
        other => panic!("expected a misconfigured directory, got {other:?}"),
    }
}

const AD_LDAPS: (FakeKind, Security) = (FakeKind::ActiveDirectory, Security::Ldaps);
const OPENLDAP_STARTTLS: (FakeKind, Security) = (FakeKind::OpenLdap, Security::StartTls);

#[tokio::test]
async fn a_right_password_signs_in_over_ldaps_with_the_stable_id_and_email() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    let account = sign_in(&fake, AD_LDAPS, ("ana", ANA_PASSWORD)).await.unwrap();
    assert_eq!(account.id, ANA_ID);
    assert_eq!(account.email.as_deref(), Some("ana@example.com"));
    // The service account looked her up, then her own bind checked the password; the referral
    // that came with the search was not followed.
    assert_eq!(
        fake.binds(),
        [FakeDirectory::BIND_DN, "CN=ana,OU=People,dc=example,dc=com"].map(str::to_owned)
    );
    assert!(
        fake.requests().iter().all(|request| request.starts_with("tls:")),
        "{:?}",
        fake.requests()
    );
}

#[tokio::test]
async fn a_right_password_signs_in_over_starttls_and_nothing_else_is_sent_in_plain() {
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    let account = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", ANA_PASSWORD)).await.unwrap();
    assert_eq!(account.id, ANA_ID);
    let requests = fake.requests();
    let plain: Vec<&String> =
        requests.iter().filter(|request| request.starts_with("plain:")).collect();
    // One plain StartTLS for each of the two connections, and nothing else in plain.
    assert_eq!(plain, ["plain:starttls", "plain:starttls"], "{requests:?}");
    assert!(requests.contains(&"tls:bind".to_owned()), "{requests:?}");
}

#[tokio::test]
async fn active_directory_takes_the_domain_before_the_name_and_the_principal_name() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    for name in ["CONTOSO\\ana", "ana@example.com", "ANA"] {
        let account = sign_in(&fake, AD_LDAPS, (name, ANA_PASSWORD)).await.unwrap();
        assert_eq!(account.id, ANA_ID, "{name}");
    }
}

#[tokio::test]
async fn a_wrong_password_is_refused_by_the_directory() {
    for (kind, security) in [AD_LDAPS, OPENLDAP_STARTTLS] {
        let fake = fake_with_ana(kind).await;
        let result = sign_in(&fake, (kind, security), ("ana", "Correct horse 2")).await;
        assert_eq!(refusal(result), Refusal::WrongPassword, "{kind:?}");
    }
}

#[tokio::test]
async fn an_empty_or_strange_password_never_reaches_the_directory() {
    // Many directories take a bind with an empty password as anonymous, and succeed: the fake
    // does too, so only the client stands in the way.
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    for (password, expected) in [("", Refusal::EmptyPassword), ("pass\0word", Refusal::BadPassword)]
    {
        let result = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", password)).await;
        assert_eq!(refusal(result), expected);
    }
    let long_name = "a".repeat(257);
    assert_eq!(
        refusal(sign_in(&fake, OPENLDAP_STARTTLS, (&long_name, ANA_PASSWORD)).await),
        Refusal::BadUserName
    );
    assert_eq!(
        refusal(sign_in(&fake, OPENLDAP_STARTTLS, ("", ANA_PASSWORD)).await),
        Refusal::BadUserName
    );
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());
}

#[tokio::test]
async fn an_unknown_name_is_refused_after_a_bind_as_nobody() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    let result = sign_in(&fake, AD_LDAPS, ("bo", ANA_PASSWORD)).await;
    assert_eq!(refusal(result), Refusal::UnknownName);
    // The bind as an entry that cannot exist makes an unknown name take as long as a wrong
    // password, so names can't be told apart by the time the answer takes.
    let binds = fake.binds();
    assert_eq!(binds.len(), 2, "{binds:?}");
    assert!(binds[1].starts_with("cn=erpcraft-no-such-entry-"), "{binds:?}");
    assert!(binds[1].ends_with(FakeDirectory::BASE_DN), "{binds:?}");
}

#[tokio::test]
async fn a_name_two_entries_have_signs_nobody_in() {
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    fake.put(FakeEntry::active(BO_ID, "ana", "Another password"));
    for password in [ANA_PASSWORD, "Another password"] {
        let result = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", password)).await;
        assert_eq!(refusal(result), Refusal::Ambiguous);
    }
    assert!(!fake.binds().iter().any(|dn| dn.starts_with("uid=ana")), "{:?}", fake.binds());
}

#[tokio::test]
async fn one_entry_of_a_search_cut_short_is_not_taken_for_the_only_one() {
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    fake.put(FakeEntry::active(BO_ID, "ana", "Another password"));
    fake.set_size_limit(1);
    let result = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", ANA_PASSWORD)).await;
    assert_eq!(refusal(result), Refusal::Ambiguous);
    assert!(!fake.binds().iter().any(|dn| dn.starts_with("uid=ana")), "{:?}", fake.binds());
}

#[tokio::test]
async fn a_name_given_to_somebody_else_before_the_bind_signs_nobody_in() {
    for (kind, security) in [AD_LDAPS, OPENLDAP_STARTTLS] {
        let fake = fake_with_ana(kind).await;
        // Bo gets Ana's DN after it was looked up: the password accepted is Bo's, the id Ana's.
        fake.replace_before_next_bind(ANA_ID, FakeEntry::active(BO_ID, "ana", "Bo's password"));
        let result = sign_in(&fake, (kind, security), ("ana", "Bo's password")).await;
        assert_eq!(refusal(result), Refusal::UnknownName, "{kind:?}");
        // Asked again, the directory says who has the name now.
        let account = sign_in(&fake, (kind, security), ("ana", "Bo's password")).await.unwrap();
        assert_eq!(account.id, BO_ID, "{kind:?}");
    }
}

#[tokio::test]
async fn a_disabled_expired_or_locked_account_is_refused() {
    for (kind, state, expected) in [
        (FakeKind::ActiveDirectory, FakeState::Disabled, Refusal::Disabled),
        (FakeKind::ActiveDirectory, FakeState::Expired, Refusal::Expired),
        (FakeKind::ActiveDirectory, FakeState::Locked, Refusal::Locked),
        (FakeKind::OpenLdap, FakeState::Disabled, Refusal::WrongPassword),
        (FakeKind::OpenLdap, FakeState::Locked, Refusal::WrongPassword),
        // OpenLDAP's bind succeeds for an expired account; the attribute read before it says.
        (FakeKind::OpenLdap, FakeState::Expired, Refusal::Expired),
    ] {
        let fake = FakeDirectory::start(kind).await;
        fake.put(FakeEntry { state, ..FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD) });
        let security =
            if kind == FakeKind::OpenLdap { Security::StartTls } else { Security::Ldaps };
        let result = sign_in(&fake, (kind, security), ("ana", ANA_PASSWORD)).await;
        assert_eq!(refusal(result), expected, "{kind:?} {state:?}");
    }
}

#[tokio::test]
async fn search_characters_in_a_name_match_themselves_only() {
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    for name in ["*", "a*", "*)(uid=*", "ana)(|(uid=*", "(", ")", "\\", "ana\0", "\\2a"] {
        let result = sign_in(&fake, OPENLDAP_STARTTLS, (name, ANA_PASSWORD)).await;
        assert_eq!(refusal(result), Refusal::UnknownName, "{name:?}");
        let filter = fake.searches().pop().unwrap();
        // The name arrived as one equality value: no wildcard and no filter of its own.
        assert_eq!(filter.matches("(uid=").count(), 1, "{filter}");
        assert!(!filter.contains("=*)") && !filter.contains("substrings"), "{filter}");
    }
    assert_eq!(fake.searches()[0], "(&(objectClass=person)(uid=\\2a))");
    assert!(!fake.binds().iter().any(|dn| dn.starts_with("uid=ana")), "{:?}", fake.binds());
}

#[tokio::test]
async fn a_server_without_encryption_gets_nothing_but_starttls() {
    let fake = FakeDirectory::start_plain().await;
    fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    let problems = misconfigured(sign_in(&fake, OPENLDAP_STARTTLS, ("ana", ANA_PASSWORD)).await);
    assert_eq!(problems, [Problem::StartTlsRefused(2)]);
    assert_eq!(fake.requests(), ["plain:starttls"]);
    assert!(fake.binds().is_empty());

    // LDAPS to it: the TLS handshake is all it gets, which it does not take for LDAP.
    let ldaps = (FakeKind::OpenLdap, Security::Ldaps);
    let result = sign_in(&fake, ldaps, ("ana", ANA_PASSWORD)).await;
    assert!(result.is_err(), "{result:?}");
    assert_eq!(fake.requests(), ["plain:starttls", "plain:not ldap"]);
    assert!(fake.binds().is_empty());
}

#[tokio::test]
async fn a_server_that_says_yes_to_starttls_but_stays_plain_gets_no_password() {
    let fake = FakeDirectory::start_plain_lying().await;
    fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    let result = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", ANA_PASSWORD)).await;
    assert!(
        matches!(result, Err(DirectoryError::Misconfigured(_) | DirectoryError::Unavailable(_))),
        "{result:?}"
    );
    assert!(fake.binds().is_empty(), "{:?}", fake.binds());
    // The client's TLS handshake was all that followed StartTLS.
    assert_eq!(fake.requests(), ["plain:starttls", "plain:not ldap"]);
}

#[tokio::test]
async fn an_untrusted_certificate_or_another_host_name_gets_no_password() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    let password = Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    for security in [Security::Ldaps, Security::StartTls] {
        let directory = directory(FakeKind::ActiveDirectory, security, vec![fake.server()]);
        let result = client().sign_in(&directory, &access(untrusted_ca_pem()), credentials).await;
        assert!(matches!(misconfigured(result).as_slice(), [Problem::Tls(_)]), "{security:?}");
        // The fake's own CA, but the server named by an address its certificate is not for.
        let directory = directory_by_address(&fake, security);
        let result = client().sign_in(&directory, &access(fake.ca_pem()), credentials).await;
        assert!(matches!(misconfigured(result).as_slice(), [Problem::Tls(_)]), "{security:?}");
    }
    assert!(fake.binds().is_empty(), "{:?}", fake.binds());
}

fn directory_by_address(fake: &FakeDirectory, security: Security) -> erpcraft_directory::Directory {
    directory(FakeKind::ActiveDirectory, security, vec![fake.server_by_address()])
}

#[tokio::test]
async fn with_the_first_server_down_the_second_answers() {
    let down = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    down.stop();
    let busy = fake_with_ana(FakeKind::ActiveDirectory).await;
    busy.set_busy(true);
    let up = fake_with_ana(FakeKind::ActiveDirectory).await;
    let servers = vec![down.server(), busy.server(), up.server()];
    let directory = directory(FakeKind::ActiveDirectory, Security::Ldaps, servers);
    // One bundle trusted for the whole directory, as an administrator would give it.
    let bundle = [busy.ca_pem(), up.ca_pem()].concat();
    let password = Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    let account = client().sign_in(&directory, &access(bundle), credentials).await.unwrap();
    assert_eq!(account.id, ANA_ID);
}

#[tokio::test]
async fn a_server_that_never_answers_is_waited_for_no_longer_than_the_limit() {
    let silent = fake_with_ana(FakeKind::ActiveDirectory).await;
    silent.set_silent(true);
    let up = fake_with_ana(FakeKind::ActiveDirectory).await;
    let password = Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    let bundle = [silent.ca_pem(), up.ca_pem()].concat();

    let alone = directory(FakeKind::ActiveDirectory, Security::Ldaps, vec![silent.server()]);
    let result = impatient_client().sign_in(&alone, &access(bundle.clone()), credentials).await;
    match result {
        Err(DirectoryError::Unavailable(failures)) => {
            assert_eq!(failures.0[0].problem, Problem::TimedOut(Step::Connect), "{failures}");
        }
        other => panic!("expected an unavailable directory, got {other:?}"),
    }

    let servers = vec![silent.server(), up.server()];
    let both = directory(FakeKind::ActiveDirectory, Security::Ldaps, servers);
    let account = impatient_client().sign_in(&both, &access(bundle), credentials).await.unwrap();
    assert_eq!(account.id, ANA_ID);
}

#[tokio::test]
async fn an_answer_ldap3_cannot_read_signs_nobody_in_and_crashes_nothing() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    fake.set_garbled(true);
    let problems = misconfigured(sign_in(&fake, AD_LDAPS, ("ana", ANA_PASSWORD)).await);
    assert_eq!(problems, [Problem::NotUnderstood(Step::Total)]);
    // The same client goes on working once the server answers properly.
    fake.set_garbled(false);
    assert!(sign_in(&fake, AD_LDAPS, ("ana", ANA_PASSWORD)).await.is_ok());
}

#[tokio::test]
async fn a_refused_service_account_stops_at_the_first_server() {
    let first = fake_with_ana(FakeKind::ActiveDirectory).await;
    let second = fake_with_ana(FakeKind::ActiveDirectory).await;
    let directory = directory(
        FakeKind::ActiveDirectory,
        Security::Ldaps,
        vec![first.server(), second.server()],
    );
    let mut access = access([first.ca_pem(), second.ca_pem()].concat());
    access.bind_password = Secret::new("not the reader's password".to_owned());
    let password = Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    let problems = misconfigured(client().sign_in(&directory, &access, credentials).await);
    assert_eq!(problems, [Problem::ServiceRefused(49)]);
    // Each try counts towards the service account's lock-out, so the second is not asked.
    assert!(second.binds().is_empty());
    assert_eq!(first.binds(), [FakeDirectory::BIND_DN]);
}

#[tokio::test]
async fn an_entry_without_a_stable_id_signs_nobody_in() {
    for (kind, security) in [AD_LDAPS, OPENLDAP_STARTTLS] {
        let fake = FakeDirectory::start(kind).await;
        fake.put(FakeEntry::active("", "ana", ANA_PASSWORD));
        let problems = misconfigured(sign_in(&fake, (kind, security), ("ana", ANA_PASSWORD)).await);
        assert_eq!(problems, [Problem::NoStableId], "{kind:?}");
        // The password was not even checked.
        assert_eq!(fake.binds(), [FakeDirectory::BIND_DN], "{kind:?}");
    }
}

#[tokio::test]
async fn an_entry_with_several_mails_or_none_has_no_email() {
    let fake = FakeDirectory::start(FakeKind::OpenLdap).await;
    let mails = vec!["ana@example.com".to_owned(), "ana@contoso.com".to_owned()];
    fake.put(FakeEntry { mails, ..FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD) });
    fake.put(FakeEntry { mails: Vec::new(), ..FakeEntry::active(BO_ID, "bo", "Bo's password") });
    let ana = sign_in(&fake, OPENLDAP_STARTTLS, ("ana", ANA_PASSWORD)).await.unwrap();
    assert_eq!((ana.id.as_str(), ana.email), (ANA_ID, None));
    let bo = sign_in(&fake, OPENLDAP_STARTTLS, ("bo", "Bo's password")).await.unwrap();
    assert_eq!((bo.id.as_str(), bo.email), (BO_ID, None));
}

#[tokio::test]
async fn a_missing_base_is_told_apart_from_a_refusal() {
    let fake = fake_with_ana(FakeKind::OpenLdap).await;
    let mut directory = directory(FakeKind::OpenLdap, Security::StartTls, vec![fake.server()]);
    directory.base_dn = "ou=nowhere,dc=example,dc=com".to_owned();
    let password = Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    let problems =
        misconfigured(client().sign_in(&directory, &access(fake.ca_pem()), credentials).await);
    assert_eq!(problems, [Problem::BaseMissing]);
}

#[tokio::test]
async fn no_error_tells_the_password_or_the_name() {
    let fake = fake_with_ana(FakeKind::ActiveDirectory).await;
    let plain = FakeDirectory::start_plain().await;
    let secret_name = "secret-user-name";
    let secret_password = "Secret password 9";
    let results = [
        sign_in(&fake, AD_LDAPS, (secret_name, secret_password)).await,
        sign_in(&fake, AD_LDAPS, ("ana", secret_password)).await,
        sign_in(&plain, OPENLDAP_STARTTLS, (secret_name, secret_password)).await,
    ];
    for result in results {
        let error = result.unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains(secret_name) && !shown.contains(secret_password), "{shown}");
        assert!(!shown.contains("CN=ana") && !shown.contains(ANA_ID), "{shown}");
    }
    let account = sign_in(&fake, AD_LDAPS, ("ana", ANA_PASSWORD)).await.unwrap();
    assert_eq!(format!("{account:?}"), "DirectoryAccount(<redacted>)");
}
