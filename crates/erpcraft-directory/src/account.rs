// SPDX-License-Identifier: AGPL-3.0-only
//! What the directory says of a person: [`DirectoryAccount`] after a sign-in, [`AccountState`]
//! at a refresh.

use std::fmt;

/// The person a sign-in found and whose password the directory accepted.
#[derive(Clone, PartialEq, Eq)]
pub struct DirectoryAccount {
    /// The directory's stable id of the entry, as text (`objectGUID` written as Microsoft writes
    /// a GUID, `entryUUID`, `ipaUniqueID` or `nsUniqueId`).
    pub id: String,
    /// The entry's email: its one `mail` value, or `None` with none or several.
    pub email: Option<String>,
}

impl fmt::Debug for DirectoryAccount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DirectoryAccount(<redacted>)")
    }
}

/// What the directory says of an account at a refresh, when there is no password to bind with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountState {
    /// The account may go on signing in.
    Active,
    /// The account is closed in one of these ways.
    Ended(Ended),
    /// No entry below the base has this id any more.
    Missing,
}

/// How an account is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Turned off by an administrator.
    Disabled,
    /// Past the end of its validity.
    Expired,
    /// Locked, after too many wrong passwords.
    Locked,
    /// An attribute that says it could not be read: taken as closed, never as fine.
    Unreadable,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_nothing_of_the_account() {
        let account =
            DirectoryAccount { id: "id-of-ana".to_owned(), email: Some("ana@example.com".into()) };
        assert_eq!(format!("{account:?}"), "DirectoryAccount(<redacted>)");
    }
}
