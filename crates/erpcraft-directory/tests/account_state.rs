// SPDX-License-Identifier: AGPL-3.0-only
//! An account's state at a refresh, read with the service account by the entry's stable id.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod support;

use erpcraft_directory::{AccountState, DirectoryError, Ended, Security};

use common::{FakeDirectory, FakeEntry, FakeKind, FakeState};
use support::{ANA_ID, ANA_PASSWORD, BO_ID, access, client, directory};

async fn state_of(
    fake: &FakeDirectory,
    kind: FakeKind,
    id: &str,
) -> Result<AccountState, DirectoryError> {
    let security = if kind == FakeKind::OpenLdap { Security::StartTls } else { Security::Ldaps };
    let directory = directory(kind, security, vec![fake.server()]);
    client().account_state(&directory, &access(fake.ca_pem()), id).await
}

#[tokio::test]
async fn disabled_expired_and_locked_all_end_an_account_at_a_refresh() {
    for kind in [FakeKind::ActiveDirectory, FakeKind::OpenLdap] {
        for (state, expected) in [
            (FakeState::Active, AccountState::Active),
            (FakeState::Disabled, AccountState::Ended(Ended::Disabled)),
            (FakeState::Expired, AccountState::Ended(Ended::Expired)),
            (FakeState::Locked, AccountState::Ended(Ended::Locked)),
        ] {
            let fake = FakeDirectory::start(kind).await;
            fake.put(FakeEntry { state, ..FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD) });
            assert_eq!(
                state_of(&fake, kind, ANA_ID).await.unwrap(),
                expected,
                "{kind:?} {state:?}"
            );
            // No password is checked at a refresh: only the service account binds.
            assert_eq!(fake.binds(), [FakeDirectory::BIND_DN], "{kind:?} {state:?}");
        }
    }
}

#[tokio::test]
async fn an_entry_that_is_gone_is_missing() {
    for kind in [FakeKind::ActiveDirectory, FakeKind::OpenLdap] {
        let fake = FakeDirectory::start(kind).await;
        fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
        fake.remove(ANA_ID);
        assert_eq!(state_of(&fake, kind, ANA_ID).await.unwrap(), AccountState::Missing, "{kind:?}");
    }
}

#[tokio::test]
async fn a_search_cut_short_is_unreadable_and_never_active() {
    let fake = FakeDirectory::start(FakeKind::OpenLdap).await;
    fake.put(FakeEntry::active(ANA_ID, "ana", ANA_PASSWORD));
    // Two entries with one id: no directory has them, but the second makes the fake cut short.
    let twin = FakeEntry::active("", "twin", "Twin's password");
    fake.put(FakeEntry { id: ANA_ID.to_uppercase(), ..twin });
    fake.set_size_limit(1);
    let state = state_of(&fake, FakeKind::OpenLdap, ANA_ID).await.unwrap();
    assert_eq!(state, AccountState::Ended(Ended::Unreadable));
}

#[tokio::test]
async fn the_id_is_matched_exactly_and_escaped() {
    let fake = FakeDirectory::start(FakeKind::OpenLdap).await;
    fake.put(FakeEntry::active(BO_ID, "bo", "Bo's password"));
    for id in ["*", "0f1e2d3c*", "x)(entryUUID=*"] {
        assert_eq!(
            state_of(&fake, FakeKind::OpenLdap, id).await.unwrap(),
            AccountState::Missing,
            "{id}"
        );
    }
    assert!(fake.searches().iter().all(|filter| !filter.contains("=*)")), "{:?}", fake.searches());
    // Active Directory's id is a GUID: anything else cannot be one, and nothing is asked.
    let ad = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    assert_eq!(state_of(&ad, FakeKind::ActiveDirectory, "*").await.unwrap(), AccountState::Missing);
    assert!(ad.requests().is_empty());
}

#[tokio::test]
async fn an_unreachable_directory_is_unavailable_not_active() {
    let fake = FakeDirectory::start(FakeKind::ActiveDirectory).await;
    fake.stop();
    let result = state_of(&fake, FakeKind::ActiveDirectory, ANA_ID).await;
    assert!(matches!(result, Err(DirectoryError::Unavailable(_))), "{result:?}");
}
