// SPDX-License-Identifier: AGPL-3.0-only
//! The search filters, with everything a person typed escaped, and the attributes asked for.
//! Pure: nothing here touches the network.

use std::fmt::Write as _;

use crate::kind::DirectoryKind;

/// The attributes the entry's state is read from, by kind.
fn state_attributes(kind: DirectoryKind) -> &'static [&'static str] {
    match kind {
        // The computed attribute is only sent when asked for by name.
        DirectoryKind::ActiveDirectory => {
            &["userAccountControl", "accountExpires", "msDS-User-Account-Control-Computed"]
        }
        DirectoryKind::OpenLdap => &["pwdAccountLockedTime", "pwdEndTime"],
        DirectoryKind::FreeIpa => &["nsAccountLock", "krbPrincipalExpiration"],
        DirectoryKind::Ds389 => &["nsAccountLock", "accountUnlockTime"],
    }
}

/// The attribute that holds the entry's stable id.
pub(crate) const fn id_attribute(kind: DirectoryKind) -> &'static str {
    match kind {
        DirectoryKind::ActiveDirectory => "objectGUID",
        DirectoryKind::OpenLdap => "entryUUID",
        DirectoryKind::FreeIpa => "ipaUniqueID",
        DirectoryKind::Ds389 => "nsUniqueId",
    }
}

/// The attribute that holds the entry's email.
pub(crate) const MAIL: &str = "mail";

/// Every attribute asked for: the id, the mail and the state, each by name, so operational
/// attributes come too and nothing else does.
pub(crate) fn attributes(kind: DirectoryKind) -> Vec<&'static str> {
    let mut names = vec![id_attribute(kind), MAIL];
    names.extend_from_slice(state_attributes(kind));
    names
}

/// The entries that are people, by kind.
fn people(kind: DirectoryKind) -> &'static str {
    match kind {
        DirectoryKind::ActiveDirectory => "(objectCategory=person)(objectClass=user)",
        DirectoryKind::OpenLdap | DirectoryKind::FreeIpa | DirectoryKind::Ds389 => {
            "(objectClass=person)"
        }
    }
}

/// The name as the directory knows it: in Active Directory `DOMAIN\name` is `name`, since the
/// domain is the base's. Elsewhere, and for a backslash that is not of that shape, the name as
/// typed.
pub(crate) fn directory_name(kind: DirectoryKind, typed: &str) -> &str {
    if kind != DirectoryKind::ActiveDirectory {
        return typed;
    }
    match typed.split_once('\\') {
        Some((domain, name)) if is_domain(domain) && !name.is_empty() && !name.contains('\\') => {
            name
        }
        _ => typed,
    }
}

/// A NetBIOS domain name: 1 to 15 letters, digits, hyphens and dots.
fn is_domain(domain: &str) -> bool {
    (1..=15).contains(&domain.len())
        && domain.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
}

/// The filter that finds the person typed as `name`: the name is escaped (RFC 4515), so `*`,
/// `(`, `)`, `\` and NUL in it are matched as themselves.
pub(crate) fn user_filter(kind: DirectoryKind, name: &str) -> String {
    let name = ldap3::ldap_escape(directory_name(kind, name));
    let match_name = match kind {
        DirectoryKind::ActiveDirectory => {
            format!("(|(sAMAccountName={name})(userPrincipalName={name}))")
        }
        DirectoryKind::OpenLdap | DirectoryKind::FreeIpa | DirectoryKind::Ds389 => {
            format!("(uid={name})")
        }
    };
    format!("(&{}{match_name})", people(kind))
}

/// The filter that finds the entry with the stable id `id_bytes`, every byte escaped.
pub(crate) fn id_filter(kind: DirectoryKind, id_bytes: &[u8]) -> String {
    format!("(&{}({}={}))", people(kind), id_attribute(kind), escape_bytes(id_bytes))
}

/// Every byte as `\xx`: valid in any filter value, whatever the bytes are.
pub(crate) fn escape_bytes(bytes: &[u8]) -> String {
    let mut escaped = String::with_capacity(bytes.len().saturating_mul(3));
    for byte in bytes {
        // Writing to a String cannot fail.
        if write!(escaped, "\\{byte:02x}").is_err() {
            break;
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_types_cannot_change_the_filter() {
        assert_eq!(
            user_filter(DirectoryKind::OpenLdap, "*)(uid=*))(|(uid=*"),
            "(&(objectClass=person)(uid=\\2a\\29\\28uid=\\2a\\29\\29\\28|\\28uid=\\2a))"
        );
        assert_eq!(
            user_filter(DirectoryKind::FreeIpa, "a\\b\0c"),
            "(&(objectClass=person)(uid=a\\5cb\\00c))"
        );
        assert_eq!(
            user_filter(DirectoryKind::ActiveDirectory, "ana"),
            "(&(objectCategory=person)(objectClass=user)\
             (|(sAMAccountName=ana)(userPrincipalName=ana)))"
        );
        for typed in ["*", "a*", "(", ")", "\\", "\0", "*)(objectClass=*"] {
            let filter = user_filter(DirectoryKind::Ds389, typed);
            assert!(ldap3::parse_filter(&filter).is_ok(), "{filter}");
            let value = filter.trim_start_matches("(&(objectClass=person)(uid=");
            assert!(!value.trim_end_matches("))").contains(['*', '(', ')', '\0']), "{filter}");
        }
    }

    #[test]
    fn a_domain_before_the_name_is_dropped_in_active_directory_only() {
        let ad = DirectoryKind::ActiveDirectory;
        assert_eq!(directory_name(ad, "CONTOSO\\ana"), "ana");
        assert_eq!(directory_name(ad, "contoso.local\\ana"), "ana");
        assert_eq!(directory_name(ad, "ana@contoso.com"), "ana@contoso.com");
        for kept in ["\\ana", "CONTOSO\\", "A\\B\\ana", "a b\\ana", "TOOLONGDOMAINNAME1\\ana"] {
            assert_eq!(directory_name(ad, kept), kept, "{kept}");
        }
        assert_eq!(directory_name(DirectoryKind::OpenLdap, "CONTOSO\\ana"), "CONTOSO\\ana");
    }

    #[test]
    fn an_id_is_escaped_byte_by_byte() {
        assert_eq!(escape_bytes(&[0x00, 0x2a, 0xff, b'a']), "\\00\\2a\\ff\\61");
        assert_eq!(
            id_filter(DirectoryKind::OpenLdap, b"a*"),
            "(&(objectClass=person)(entryUUID=\\61\\2a))"
        );
        assert!(ldap3::parse_filter(&id_filter(DirectoryKind::ActiveDirectory, &[0; 16])).is_ok());
    }

    #[test]
    fn the_state_is_asked_for_by_name() {
        assert_eq!(
            attributes(DirectoryKind::ActiveDirectory),
            [
                "objectGUID",
                "mail",
                "userAccountControl",
                "accountExpires",
                "msDS-User-Account-Control-Computed"
            ]
        );
        assert_eq!(
            attributes(DirectoryKind::Ds389),
            ["nsUniqueId", "mail", "nsAccountLock", "accountUnlockTime"]
        );
    }
}
