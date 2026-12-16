// SPDX-License-Identifier: AGPL-3.0-only
//! 389 Directory Server: what differs from the other kinds, as a real one (the project's own
//! container image) showed it on 2026-12-15.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod support;

use erpcraft_directory::{
    AccountState, Credentials, Directory, Ended, Security, StateAnswer, UserCheck, UserLookup,
};

use common::{FakeDirectory, FakeEntry, FakeKind, FakeState};
use support::{ANA_PASSWORD, access, client, directory};

/// Ana's `nsUniqueId`, in 389 DS's own grouping.
const ANA_ID: &str = "e8ac48a0-f8e511f1-9c9bb981-8d19570e";

/// A 389 DS with Ana in `state`, and its settings.
async fn with_ana(state: FakeState) -> (FakeDirectory, Directory) {
    let fake = FakeDirectory::start(FakeKind::Ds389).await;
    fake.put(FakeEntry { state, ..FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD) });
    let directory = directory(FakeKind::Ds389, Security::Ldaps, vec![fake.server()]);
    (fake, directory)
}

async fn looked_up((fake, directory): &(FakeDirectory, Directory)) -> UserLookup {
    let report = client().check(directory, &access(fake.ca_pem()), Some("ana")).await;
    match report.user {
        Some(UserCheck::Found(lookup)) => lookup,
        other => panic!("expected Ana to be looked up, got {other:?}"),
    }
}

async fn state_at_refresh((fake, directory): &(FakeDirectory, Directory)) -> AccountState {
    client().account_state(directory, &access(fake.ca_pem()), ANA_ID).await.unwrap()
}

#[tokio::test]
async fn a_person_signs_in_and_is_known_by_their_unique_id() {
    let (fake, directory) = with_ana(FakeState::Active).await;
    let password = erpcraft_secrets::Secret::new(ANA_PASSWORD.to_owned());
    let credentials = Credentials { user_name: "ana", password: &password };
    let signed_in = client().sign_in(&directory, &access(fake.ca_pem()), credentials).await;
    assert_eq!(signed_in.unwrap().id, ANA_ID);
}

#[tokio::test]
async fn a_refresh_sees_a_disabled_and_a_locked_account_but_not_one_expired_by_policy() {
    for (state, expected) in [
        (FakeState::Disabled, AccountState::Ended(Ended::Disabled)),
        (FakeState::Locked, AccountState::Ended(Ended::Locked)),
        (FakeState::Expired, AccountState::Active),
    ] {
        assert_eq!(state_at_refresh(&with_ana(state).await).await, expected, "{state:?}");
    }
}

#[tokio::test]
async fn check_does_not_take_an_attribute_it_may_not_read_for_a_no() {
    let stage = with_ana(FakeState::Disabled).await;
    assert_eq!(looked_up(&stage).await.disabled, StateAnswer::Yes);
    stage.0.hide("nsAccountLock");
    let lookup = looked_up(&stage).await;
    assert_eq!(lookup.disabled, StateAnswer::Unreadable);
    assert_eq!(lookup.locked, StateAnswer::No, "this one may be read");
    assert!(!lookup.can_sign_in());
    stage.0.hide("accountUnlockTime");
    assert_eq!(looked_up(&stage).await.locked, StateAnswer::Unreadable);
}
