// SPDX-License-Identifier: AGPL-3.0-only
//! The fake directory's entries as each kind of directory shows them: their DNs, their
//! attributes, and what a bind as one of them answers.

use super::{FakeEntry, FakeKind, FakeState};

/// Attributes: each name with its values.
pub type Attributes = Vec<(String, Vec<Vec<u8>>)>;

/// The base every entry is below.
pub const BASE_DN: &str = "dc=example,dc=com";

/// A time long past, as LDAP writes it.
const PAST: &str = "20010101000000Z";

/// A time far off.
const FAR_OFF: &str = "29991231235959Z";

/// The same moment as [`PAST`] in Active Directory's 100 ns since 1601.
const PAST_FILETIME: &str = "126227808000000000";

/// What Active Directory says about a refused bind, with its reason.
fn ad_refusal(subcode: &str) -> String {
    format!(
        "80090308: LdapErr: DSID-0C09044E, comment: AcceptSecurityContext error, data {subcode}, v4563"
    )
}

/// The entry's DN.
pub fn dn(kind: FakeKind, entry: &FakeEntry) -> String {
    match kind {
        FakeKind::ActiveDirectory => format!("CN={},OU=People,{BASE_DN}", entry.user_name),
        FakeKind::OpenLdap | FakeKind::Ds389 => {
            format!("uid={},ou=people,{BASE_DN}", entry.user_name)
        }
    }
}

/// Every attribute of the entry, as the directory of `kind` holds it.
pub fn attributes(kind: FakeKind, entry: &FakeEntry) -> Attributes {
    let text = |name: &str, values: &[&str]| {
        (name.to_owned(), values.iter().map(|value| value.as_bytes().to_vec()).collect())
    };
    let mut attributes: Attributes = Vec::new();
    if !entry.mails.is_empty() {
        let mails: Vec<&str> = entry.mails.iter().map(String::as_str).collect();
        attributes.push(text("mail", &mails));
    }
    match kind {
        FakeKind::ActiveDirectory => {
            let principal = format!("{}@example.com", entry.user_name);
            attributes
                .push(text("objectClass", &["top", "person", "organizationalPerson", "user"]));
            attributes.push(text("objectCategory", &["person"]));
            attributes.push(text("sAMAccountName", &[&entry.user_name]));
            attributes.push(text("userPrincipalName", &[&principal]));
            if let Some(guid) = guid_bytes(&entry.id) {
                attributes.push(("objectGUID".to_owned(), vec![guid]));
            }
            let (control, expires, computed) = match entry.state {
                FakeState::Active => ("512", "9223372036854775807", "0"),
                FakeState::Disabled => ("514", "9223372036854775807", "0"),
                FakeState::Expired => ("512", PAST_FILETIME, "0"),
                FakeState::Locked => ("512", "9223372036854775807", "16"),
            };
            attributes.push(text("userAccountControl", &[control]));
            attributes.push(text("accountExpires", &[expires]));
            attributes.push(text("msDS-User-Account-Control-Computed", &[computed]));
        }
        FakeKind::OpenLdap => {
            attributes.push(text("objectClass", &["top", "person", "inetOrgPerson"]));
            attributes.push(text("uid", &[&entry.user_name]));
            if !entry.id.is_empty() {
                attributes.push(text("entryUUID", &[&entry.id]));
            }
            match entry.state {
                FakeState::Active => {}
                FakeState::Disabled => {
                    attributes.push(text("pwdAccountLockedTime", &["000001010000Z"]))
                }
                FakeState::Expired => attributes.push(text("pwdEndTime", &[PAST])),
                FakeState::Locked => attributes.push(text("pwdAccountLockedTime", &[PAST])),
            }
        }
        FakeKind::Ds389 => {
            attributes.push(text("objectClass", &["top", "person", "inetOrgPerson"]));
            attributes.push(text("uid", &[&entry.user_name]));
            if !entry.id.is_empty() {
                attributes.push(text("nsUniqueId", &[&entry.id]));
            }
            match entry.state {
                // An account expired by policy shows nothing of it.
                FakeState::Active | FakeState::Expired => {}
                FakeState::Disabled => attributes.push(text("nsAccountLock", &["true"])),
                FakeState::Locked => attributes.push(text("accountUnlockTime", &[FAR_OFF])),
            }
        }
    }
    attributes
}

/// What a bind as the entry with `password` answers: the result code and its text. An empty
/// password is an unauthenticated bind, which succeeds, as on many real servers: the client must
/// never send one.
pub fn bind(kind: FakeKind, entry: &FakeEntry, password: &[u8]) -> (i64, String) {
    if password.is_empty() {
        return (0, String::new());
    }
    let is_right = password == entry.password.as_bytes();
    match (kind, entry.state) {
        (FakeKind::ActiveDirectory, _) if !is_right => (49, ad_refusal("52e")),
        (FakeKind::ActiveDirectory, FakeState::Active) => (0, String::new()),
        (FakeKind::ActiveDirectory, FakeState::Disabled) => (49, ad_refusal("533")),
        (FakeKind::ActiveDirectory, FakeState::Expired) => (49, ad_refusal("701")),
        (FakeKind::ActiveDirectory, FakeState::Locked) => (49, ad_refusal("775")),
        // OpenLDAP's password policy refuses a locked account at the bind but leaves an expired
        // one to the attribute, which the client reads after the bind.
        (FakeKind::OpenLdap, FakeState::Active | FakeState::Expired) if is_right => {
            (0, String::new())
        }
        (FakeKind::Ds389, FakeState::Active) if is_right => (0, String::new()),
        (FakeKind::OpenLdap | FakeKind::Ds389, _) => (49, String::new()),
    }
}

/// What a bind as a DN that is no entry's answers.
pub fn bind_nobody(kind: FakeKind) -> (i64, String) {
    match kind {
        FakeKind::ActiveDirectory => (49, ad_refusal("52e")),
        FakeKind::OpenLdap | FakeKind::Ds389 => (49, String::new()),
    }
}

/// A GUID as Microsoft writes it, as the 16 bytes `objectGUID` holds: the first three groups
/// little-endian. Written here apart from the client's own code, so each checks the other.
pub fn guid_bytes(text: &str) -> Option<Vec<u8>> {
    let groups: Vec<&str> = text.split('-').collect();
    let [a, b, c, d, e] = groups.as_slice() else { return None };
    let hex = |group: &str| -> Option<Vec<u8>> {
        (0..group.len())
            .step_by(2)
            .map(|at| {
                group.get(at..at.checked_add(2)?).and_then(|pair| u8::from_str_radix(pair, 16).ok())
            })
            .collect()
    };
    let (mut a, mut b, mut c) = (hex(a)?, hex(b)?, hex(c)?);
    let (d, e) = (hex(d)?, hex(e)?);
    if [a.len(), b.len(), c.len(), d.len(), e.len()] != [4, 2, 2, 2, 6] {
        return None;
    }
    a.reverse();
    b.reverse();
    c.reverse();
    Some([a, b, c, d, e].concat())
}
