// SPDX-License-Identifier: AGPL-3.0-only
//! `check`: every server tried, and what the directory says of one person.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod support;

use erpcraft_directory::{Problem, Security, StateAnswer, UserCheck, UserLookup};

use common::{FakeDirectory, FakeEntry, FakeKind, FakeState, untrusted_ca_pem};
use support::{ANA_ID, ANA_PASSWORD, BO_ID, access, client, directory};

fn found(user: Option<UserCheck>) -> UserLookup {
    match user {
        Some(UserCheck::Found(lookup)) => lookup,
        other => panic!("expected the person to be looked up, got {other:?}"),
    }
}

#[tokio::test]
async fn each_server_says_what_is_wrong_with_it() {
    let good = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let plain = FakeDirectory::start_plain().await;
    let down = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    down.stop();
    let servers = vec![good.server(), plain.server(), down.server(), "not a server".to_owned()];
    let directory = directory(FakeKind::ActiveDirectory, Security::StartTls, servers);
    let report = client().check(&directory, &access(good.ca_pem()), None).await;
    let problems: Vec<Option<Problem>> =
        report.servers.iter().map(|server| server.problem.clone()).collect();
    assert_eq!(problems[0], None);
    assert_eq!(problems[1], Some(Problem::StartTlsRefused(2)));
    // Windows may take longer than the limit to say that nobody listens.
    let is_down = matches!(
        problems[2],
        Some(Problem::Unreachable(_) | Problem::TimedOut(erpcraft_directory::Step::Connect))
    );
    assert!(is_down, "{problems:?}");
    assert_eq!(problems[3], Some(Problem::BadServer));
    assert!(report.can_sign_in());
    // Nothing but the service account bound.
    assert_eq!(good.binds(), [FakeDirectory::BIND_DN]);
}

#[tokio::test]
async fn an_untrusted_certificate_a_wrong_password_and_a_missing_base_are_named() {
    let fake = FakeDirectory::start(FakeKind::OpenLdap).await;
    let mut directory = directory(FakeKind::OpenLdap, Security::Ldaps, vec![fake.server()]);
    let report = client().check(&directory, &access(untrusted_ca_pem()), None).await;
    assert!(matches!(report.servers[0].problem, Some(Problem::Tls(_))), "{report:?}");
    assert!(!report.can_sign_in());

    let mut wrong = access(fake.ca_pem());
    wrong.bind_password = erpcraft_secrets::Secret::new("wrong".to_owned());
    let report = client().check(&directory, &wrong, None).await;
    assert_eq!(report.servers[0].problem, Some(Problem::ServiceRefused(49)));

    directory.base_dn = "ou=nowhere,dc=example,dc=com".to_owned();
    let report = client().check(&directory, &access(fake.ca_pem()), None).await;
    assert_eq!(report.servers[0].problem, Some(Problem::BaseMissing));

    let report = client().check(&directory, &access(b"not a certificate".to_vec()), None).await;
    assert!(matches!(report.servers[0].problem, Some(Problem::BadCertificates(_))), "{report:?}");
}

#[tokio::test]
async fn a_refused_service_account_is_not_tried_at_the_next_server() {
    let first = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let second = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let servers = vec![first.server(), second.server()];
    let directory = directory(FakeKind::ActiveDirectory, Security::Ldaps, servers);
    let mut wrong = access(first.ca_pem());
    wrong.bind_password = erpcraft_secrets::Secret::new("wrong".to_owned());
    let report = client().check(&directory, &wrong, Some("ana")).await;
    assert_eq!(report.servers[0].problem, Some(Problem::ServiceRefused(49)));
    assert_eq!(report.servers[1].problem, Some(Problem::NotTried));
    assert!(second.requests().is_empty(), "{:?}", second.requests());
    assert!(!report.can_sign_in());
}

#[tokio::test]
async fn a_person_is_looked_up_before_a_later_server_refuses_the_service_account() {
    let first = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let second = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    first.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    second.refuse_service();
    let third = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    let servers = vec![first.server(), second.server(), third.server()];
    let directory = directory(FakeKind::ActiveDirectory, Security::Ldaps, servers);
    // The third is trusted too: were it asked, its record would show it.
    let access = access([first.ca_pem(), second.ca_pem(), third.ca_pem()].concat());
    let report = client().check(&directory, &access, Some("ana")).await;
    assert_eq!(report.servers[0].problem, None);
    assert_eq!(report.servers[1].problem, Some(Problem::ServiceRefused(49)));
    assert_eq!(report.servers[2].problem, Some(Problem::NotTried));
    assert!(third.requests().is_empty(), "nobody binds after a refusal");
    assert_eq!(found(report.user.clone()).stable_id.as_deref(), Some(ANA_ID));
    // A sign-in gets its answer at the first server and never asks the second.
    assert!(report.can_sign_in());
}

#[tokio::test]
async fn a_person_is_looked_up_without_their_password() {
    let fake = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    fake.put(FakeEntry {
        state: FakeState::Locked,
        ..FakeEntry::active(BO_ID, "bo", "Bo's password")
    });
    fake.put(FakeEntry::active("", "cy", "Cy's password"));
    let directory = directory(FakeKind::ActiveDirectory, Security::Ldaps, vec![fake.server()]);
    let access = access(fake.ca_pem());

    let report = client().check(&directory, &access, Some("ana")).await;
    let ana = found(report.user.clone());
    assert_eq!((ana.entries, ana.stable_id.as_deref(), ana.mails), (1, Some(ANA_ID), 1));
    assert_eq!(ana.email.as_deref(), Some("ana@example.com"));
    assert_eq!([ana.disabled, ana.expired, ana.locked], [StateAnswer::No; 3]);
    assert!(report.can_sign_in());
    let debug = format!("{ana:?}");
    assert!(!debug.contains("ana@example.com") && !debug.contains(ANA_ID), "{debug}");

    let report = client().check(&directory, &access, Some("bo")).await;
    assert_eq!(found(report.user.clone()).locked, StateAnswer::Yes);
    assert!(!report.can_sign_in());

    let report = client().check(&directory, &access, Some("cy")).await;
    assert_eq!(found(report.user.clone()).stable_id, None);
    assert!(!report.can_sign_in());

    let report = client().check(&directory, &access, Some("nobody")).await;
    assert_eq!(found(report.user.clone()).entries, 0);
    assert!(!report.can_sign_in());

    assert!(fake.binds().iter().all(|dn| dn == FakeDirectory::BIND_DN), "{:?}", fake.binds());
}

#[tokio::test]
async fn with_no_server_working_nobody_is_looked_up() {
    let down = FakeDirectory::start(FakeKind::OpenLdap).await;
    down.stop();
    let directory = directory(FakeKind::OpenLdap, Security::StartTls, vec![down.server()]);
    let report = client().check(&directory, &access(down.ca_pem()), Some("ana")).await;
    assert_eq!(report.user, Some(UserCheck::NoServer));
    assert!(!report.can_sign_in());
}
