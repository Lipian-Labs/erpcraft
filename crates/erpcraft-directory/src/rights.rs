// SPDX-License-Identifier: AGPL-3.0-only
//! What the service account may read of an entry, in the words of the "get effective rights"
//! control of 389 Directory Server, which FreeIPA is built on. An attribute that is not sent is
//! either not there or not for this account to see; only this tells the two apart. Any account may
//! ask it about itself. Active Directory and OpenLDAP have no such control.

use crate::entry::Entry;
use crate::kind::DirectoryKind;

/// The control's OID.
pub(crate) const GET_EFFECTIVE_RIGHTS: &str = "1.3.6.1.4.1.42.2.27.9.5.2";

/// The attribute the answer comes in: `mail:rsc, nsAccountLock:none`.
const ATTRIBUTE_LEVEL_RIGHTS: &str = "attributeLevelRights";

/// Whether directories of `kind` answer the control.
pub(crate) const fn can_be_asked(kind: DirectoryKind) -> bool {
    matches!(kind, DirectoryKind::FreeIpa | DirectoryKind::Ds389)
}

/// Whether `entry`, read with the control, says its attribute `name` may not be read. `false` when
/// it says nothing of it.
pub(crate) fn is_hidden(entry: &Entry, name: &str) -> bool {
    entry
        .values(ATTRIBUTE_LEVEL_RIGHTS)
        .into_iter()
        .filter_map(|value| std::str::from_utf8(value).ok())
        .flat_map(|value| value.split(','))
        .filter_map(|right| right.trim().split_once(':'))
        .any(|(attribute, rights)| attribute.eq_ignore_ascii_case(name) && !rights.contains('r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_attribute_said_to_be_unreadable_is_hidden() {
        let rights = b"mail:rsc, nsAccountLock:none, accountUnlockTime:sc".as_slice();
        let entry = Entry::of("uid=ana", &[("attributeLevelRights", rights)]);
        assert!(!is_hidden(&entry, "mail"));
        assert!(is_hidden(&entry, "nsaccountlock"));
        assert!(is_hidden(&entry, "accountUnlockTime"));
        assert!(!is_hidden(&entry, "uid"), "not spoken of");
        assert!(!is_hidden(&Entry::of("uid=ana", &[]), "nsAccountLock"), "no answer");
    }
}
