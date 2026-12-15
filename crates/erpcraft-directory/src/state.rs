// SPDX-License-Identifier: AGPL-3.0-only
//! Whether an account is closed, from its entry's attributes. Pure: the entry and the time come
//! in, nothing here touches the network or reads a clock.
//!
//! | Kind | Disabled | Expired | Locked |
//! |---|---|---|---|
//! | Active Directory | `userAccountControl` bit 0x2 | `accountExpires` in the past | `msDS-User-Account-Control-Computed` bit 0x10 |
//! | OpenLDAP | `pwdAccountLockedTime` = `000001010000Z` | `pwdEndTime` in the past | any other `pwdAccountLockedTime` |
//! | FreeIPA | `nsAccountLock` true | `krbPrincipalExpiration` in the past | only the bind says |
//! | 389 DS | `nsAccountLock` true | only the bind says | `accountUnlockTime` in the future, or `19700101000000Z` |
//!
//! An attribute that is absent says "no", except the two Active Directory always has
//! (`userAccountControl`, and the computed one when asked for), whose absence means the service
//! account may not read them. A value that cannot be read, or several values, say "unreadable".

use crate::account::{AccountState, Ended};
use crate::entry::{Entry, One};
use crate::kind::DirectoryKind;
use crate::time::{FileTime, UnixTime, file_time, generalized_time};

/// OpenLDAP's `pwdAccountLockedTime` for an account an administrator locked for good.
const OPENLDAP_DISABLED: &[u8] = b"000001010000Z";

/// 389 DS's `accountUnlockTime` for an account locked until an administrator unlocks it.
const DS389_LOCKED_FOR_GOOD: &[u8] = b"19700101000000Z";

/// `userAccountControl`: the account is disabled.
const UAC_ACCOUNTDISABLE: i64 = 0x2;

/// `msDS-User-Account-Control-Computed`: the account is locked out.
const UAC_LOCKOUT: i64 = 0x10;

/// One answer read from the entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    Yes,
    No,
    Unreadable,
}

/// The three answers for one entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Assessment {
    disabled: Check,
    expired: Check,
    locked: Check,
}

impl Assessment {
    /// What the entry of `kind` says at `now` (`None` when the clock could not be read: every
    /// time then counts as unreadable).
    pub(crate) fn of(kind: DirectoryKind, entry: &Entry, now: Option<UnixTime>) -> Self {
        match kind {
            DirectoryKind::ActiveDirectory => active_directory(entry, now),
            DirectoryKind::OpenLdap => openldap(entry, now),
            DirectoryKind::FreeIpa => Self {
                disabled: account_lock(entry),
                expired: past(entry.one("krbPrincipalExpiration"), now),
                locked: Check::No,
            },
            DirectoryKind::Ds389 => Self {
                disabled: account_lock(entry),
                expired: Check::No,
                locked: ds389_locked(entry.one("accountUnlockTime"), now),
            },
        }
    }

    /// The state at a refresh, when no bind has spoken: all three count.
    pub(crate) fn at_refresh(self) -> AccountState {
        self.state([self.disabled, self.expired, self.locked])
    }

    /// The state after a bind that succeeded: disabled and expired count, locked does not, since
    /// the attribute can be left over and the bind already said.
    pub(crate) fn after_bind(self) -> AccountState {
        self.state([self.disabled, self.expired, Check::No])
    }

    fn state(self, [disabled, expired, locked]: [Check; 3]) -> AccountState {
        let checks =
            [(disabled, Ended::Disabled), (expired, Ended::Expired), (locked, Ended::Locked)];
        if let Some((_, ended)) = checks.iter().find(|(check, _)| *check == Check::Yes) {
            return AccountState::Ended(*ended);
        }
        if checks.iter().any(|(check, _)| *check == Check::Unreadable) {
            return AccountState::Ended(Ended::Unreadable);
        }
        AccountState::Active
    }

    /// Whether the entry says disabled, expired and locked, for `check`: `None` for unreadable.
    pub(crate) fn answers(self) -> [Option<bool>; 3] {
        let answer = |check| match check {
            Check::Yes => Some(true),
            Check::No => Some(false),
            Check::Unreadable => None,
        };
        [answer(self.disabled), answer(self.expired), answer(self.locked)]
    }
}

fn active_directory(entry: &Entry, now: Option<UnixTime>) -> Assessment {
    let flag = |name, bit: i64, absent: Check| match entry.one(name) {
        One::Absent => absent,
        One::Value(value) => match text(value).and_then(|text| text.trim().parse::<i64>().ok()) {
            Some(flags) if flags & bit != 0 => Check::Yes,
            Some(_) => Check::No,
            None => Check::Unreadable,
        },
        One::Several => Check::Unreadable,
    };
    let expired = match entry.one("accountExpires") {
        One::Absent => Check::No,
        One::Value(value) => match (text(value).and_then(file_time), now) {
            (Some(FileTime::Never), _) => Check::No,
            (Some(FileTime::At(end)), Some(now)) => yes_if(end <= now),
            _ => Check::Unreadable,
        },
        One::Several => Check::Unreadable,
    };
    Assessment {
        disabled: flag("userAccountControl", UAC_ACCOUNTDISABLE, Check::Unreadable),
        expired,
        locked: flag("msDS-User-Account-Control-Computed", UAC_LOCKOUT, Check::Unreadable),
    }
}

fn openldap(entry: &Entry, now: Option<UnixTime>) -> Assessment {
    let (disabled, locked) = match entry.one("pwdAccountLockedTime") {
        One::Absent => (Check::No, Check::No),
        One::Value(OPENLDAP_DISABLED) => (Check::Yes, Check::No),
        One::Value(value) if text(value).and_then(generalized_time).is_some() => {
            (Check::No, Check::Yes)
        }
        One::Value(_) | One::Several => (Check::Unreadable, Check::Unreadable),
    };
    Assessment { disabled, expired: past(entry.one("pwdEndTime"), now), locked }
}

/// `nsAccountLock`: `TRUE` or `FALSE`, in any case.
fn account_lock(entry: &Entry) -> Check {
    match entry.one("nsAccountLock") {
        One::Absent => Check::No,
        One::Value(value) if value.eq_ignore_ascii_case(b"true") => Check::Yes,
        One::Value(value) if value.eq_ignore_ascii_case(b"false") => Check::No,
        One::Value(_) | One::Several => Check::Unreadable,
    }
}

/// A GeneralizedTime that is now or past.
fn past(attribute: One<'_>, now: Option<UnixTime>) -> Check {
    match attribute {
        One::Absent => Check::No,
        One::Value(value) => match (text(value).and_then(generalized_time), now) {
            (Some(end), Some(now)) => yes_if(end <= now),
            _ => Check::Unreadable,
        },
        One::Several => Check::Unreadable,
    }
}

/// 389 DS's `accountUnlockTime`: locked until then, or for good.
fn ds389_locked(attribute: One<'_>, now: Option<UnixTime>) -> Check {
    match attribute {
        One::Value(DS389_LOCKED_FOR_GOOD) => Check::Yes,
        One::Value(value) => match (text(value).and_then(generalized_time), now) {
            (Some(until), Some(now)) => yes_if(until > now),
            _ => Check::Unreadable,
        },
        One::Absent => Check::No,
        One::Several => Check::Unreadable,
    }
}

fn yes_if(condition: bool) -> Check {
    if condition { Check::Yes } else { Check::No }
}

fn text(value: &[u8]) -> Option<&str> {
    std::str::from_utf8(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-15T09:30:00Z.
    const NOW: UnixTime = UnixTime::from_secs(1_797_327_000);

    const ACTIVE: AccountState = AccountState::Active;

    /// The state after a bind and at a refresh.
    fn state(kind: DirectoryKind, attributes: &[(&str, &[u8])]) -> (AccountState, AccountState) {
        let assessment = Assessment::of(kind, &Entry::of("cn=x", attributes), Some(NOW));
        (assessment.after_bind(), assessment.at_refresh())
    }

    fn ended(how: Ended) -> AccountState {
        AccountState::Ended(how)
    }

    /// An Active Directory entry that is fine but for `changed` (a name without a value drops
    /// the attribute).
    fn ad(changed: &[(&'static str, Option<&'static [u8]>)]) -> (AccountState, AccountState) {
        let fine: [(&str, &[u8]); 3] = [
            ("userAccountControl", b"512"),
            ("accountExpires", b"9223372036854775807"),
            ("msDS-User-Account-Control-Computed", b"0"),
        ];
        let mut attributes: Vec<(&str, &[u8])> = fine
            .into_iter()
            .filter(|(name, _)| !changed.iter().any(|(other, _)| other == name))
            .collect();
        attributes
            .extend(changed.iter().filter_map(|(name, value)| value.map(|value| (*name, value))));
        state(DirectoryKind::ActiveDirectory, &attributes)
    }

    #[test]
    fn active_directory_reads_its_flags_and_its_1601_times() {
        let (uac, expires, computed) =
            ("userAccountControl", "accountExpires", "msDS-User-Account-Control-Computed");
        let both = |how| (ended(how), ended(how));
        assert_eq!(ad(&[]), (ACTIVE, ACTIVE));
        assert_eq!(ad(&[(uac, Some(b"514"))]), both(Ended::Disabled));
        // 2025-12-14T07:40:00Z: expired.
        assert_eq!(ad(&[(expires, Some(b"134101716000000000"))]), both(Ended::Expired));
        assert_eq!(ad(&[(expires, Some(b"0"))]), (ACTIVE, ACTIVE));
        assert_eq!(ad(&[(expires, None)]), (ACTIVE, ACTIVE));
        assert_eq!(ad(&[(expires, Some(b"soon"))]), both(Ended::Unreadable));
        assert_eq!(ad(&[(computed, Some(b"16"))]), (ACTIVE, ended(Ended::Locked)));
        assert_eq!(ad(&[(computed, None)]), (ACTIVE, ended(Ended::Unreadable)));
        assert_eq!(ad(&[(uac, None)]), both(Ended::Unreadable));
        assert_eq!(ad(&[(uac, Some(b"many"))]), both(Ended::Unreadable));
        assert_eq!(ad(&[(uac, Some(b"512")), (uac, Some(b"514"))]), both(Ended::Unreadable));
    }

    #[test]
    fn openldap_tells_disabled_from_locked_by_the_lock_time() {
        let kind = DirectoryKind::OpenLdap;
        let both = |how| (ended(how), ended(how));
        assert_eq!(state(kind, &[]), (ACTIVE, ACTIVE));
        assert_eq!(
            state(kind, &[("pwdAccountLockedTime", b"000001010000Z")]),
            both(Ended::Disabled)
        );
        assert_eq!(
            state(kind, &[("pwdAccountLockedTime", b"20261215080000Z")]),
            (ACTIVE, ended(Ended::Locked))
        );
        assert_eq!(state(kind, &[("pwdAccountLockedTime", b"yesterday")]), both(Ended::Unreadable));
        assert_eq!(state(kind, &[("pwdEndTime", b"20261215093000Z")]), both(Ended::Expired));
        assert_eq!(state(kind, &[("pwdEndTime", b"20261215093001Z")]), (ACTIVE, ACTIVE));
    }

    #[test]
    fn freeipa_and_389_read_the_account_lock() {
        let both = |how| (ended(how), ended(how));
        for kind in [DirectoryKind::FreeIpa, DirectoryKind::Ds389] {
            assert_eq!(state(kind, &[]), (ACTIVE, ACTIVE), "{kind:?}");
            assert_eq!(state(kind, &[("nsAccountLock", b"TRUE")]), both(Ended::Disabled));
            assert_eq!(state(kind, &[("nsAccountLock", b"false")]), (ACTIVE, ACTIVE));
            assert_eq!(
                state(kind, &[("nsAccountLock", b"true"), ("nsAccountLock", b"false")]),
                both(Ended::Unreadable)
            );
        }
        let ipa = DirectoryKind::FreeIpa;
        assert_eq!(
            state(ipa, &[("krbPrincipalExpiration", b"20260101000000Z")]),
            both(Ended::Expired)
        );
        let ds = DirectoryKind::Ds389;
        let locked = (ACTIVE, ended(Ended::Locked));
        assert_eq!(state(ds, &[("accountUnlockTime", b"20261215100000Z")]), locked);
        assert_eq!(state(ds, &[("accountUnlockTime", b"20261215090000Z")]), (ACTIVE, ACTIVE));
        assert_eq!(state(ds, &[("accountUnlockTime", b"19700101000000Z")]), locked);
    }

    #[test]
    fn without_a_clock_every_time_is_unreadable() {
        let entry = Entry::of("cn=x", &[("pwdEndTime", b"20991231000000Z")]);
        let assessment = Assessment::of(DirectoryKind::OpenLdap, &entry, None);
        assert_eq!(assessment.at_refresh(), ended(Ended::Unreadable));
    }
}
