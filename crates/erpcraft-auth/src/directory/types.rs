// SPDX-License-Identifier: AGPL-3.0-only
//! What the directory methods take and give. Those that hold a name a person typed, or a
//! directory's id for a person, show none of it in `Debug`.

use std::fmt;
use std::net::IpAddr;

use crate::ids::{Principal, TenantId};
use crate::provider::{ProviderIdentity, ProviderKind, SignInProviderSettings};
use crate::session::SessionTokens;

/// Which directory a tenant has: how a name is looked up in it, and which attribute is an entry's
/// stable id. The words are erpcraft-directory's too, so the server converts by word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryKind {
    /// Microsoft Active Directory.
    ActiveDirectory,
    /// OpenLDAP.
    OpenLdap,
    /// FreeIPA.
    FreeIpa,
    /// 389 Directory Server.
    Ds389,
}

impl DirectoryKind {
    /// Every kind.
    pub const ALL: [Self; 4] = [Self::ActiveDirectory, Self::OpenLdap, Self::FreeIpa, Self::Ds389];

    /// The word for the kind: the `sign_in_directories.kind` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ActiveDirectory => "active-directory",
            Self::OpenLdap => "openldap",
            Self::FreeIpa => "freeipa",
            Self::Ds389 => "389ds",
        }
    }

    /// The kind `word` names, if it is one of them.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == word)
    }

    /// What people call it, the label of a directory nobody named.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ActiveDirectory => "Active Directory",
            Self::OpenLdap => "OpenLDAP",
            Self::FreeIpa => "FreeIPA",
            Self::Ds389 => "389 Directory Server",
        }
    }
}

/// How the connection to a directory is protected. There is no plain LDAP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectorySecurity {
    /// LDAP over TLS from the first byte (port 636 by default).
    Ldaps,
    /// StartTLS before anything else is sent (port 389 by default).
    StartTls,
}

impl DirectorySecurity {
    /// Both.
    pub const ALL: [Self; 2] = [Self::Ldaps, Self::StartTls];

    /// The word for it: the `sign_in_directories.security` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ldaps => "ldaps",
            Self::StartTls => "starttls",
        }
    }

    /// The security `word` names, if it is one of them.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|security| security.as_str() == word)
    }
}

/// A tenant's directory: what [`crate::ProviderKind::Directory`] holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectorySettings {
    /// Which directory it is.
    pub kind: DirectoryKind,
    /// LDAPS or StartTLS.
    pub security: DirectorySecurity,
    /// 1 to 5 of `host` or `host:port`, tried in order.
    pub servers: Vec<String>,
    /// Where entries are looked for, as typed.
    pub base_dn: String,
    /// The read-only service account that looks people up.
    pub bind_dn: String,
    /// The name of the file of certificates to trust for this directory alone; `None` trusts the
    /// system's.
    pub ca_name: Option<String>,
}

/// What a directory sign-in starts from.
#[derive(Clone, Copy)]
pub struct BeginDirectorySignIn<'input> {
    /// The directory user name as typed.
    pub user_name: &'input str,
    /// The address the request came from, for the per-address limit and the record.
    pub client_address: IpAddr,
}

/// A directory sign-in whose limits were checked and that is counted as under way until
/// [`crate::AuthService::finish_directory_sign_in`] takes it, with the tenant's provider as it was
/// read then: the directory is asked with exactly these settings, and the sign-in is refused if
/// they changed before it finishes. Only [`crate::AuthService::begin_directory_sign_in`] makes one.
pub struct DirectoryAttempt {
    pub(crate) tenant: TenantId,
    /// The row under way.
    pub(crate) id: i64,
    /// The name as the limits key it.
    pub(crate) user_name: String,
    pub(crate) client_address: IpAddr,
    /// The tenant's provider when the sign-in began; always a directory.
    pub(crate) settings: SignInProviderSettings,
}

impl DirectoryAttempt {
    /// The tenant it is for.
    #[must_use]
    pub const fn tenant(&self) -> TenantId {
        self.tenant
    }

    /// The tenant's provider as it was when the sign-in began: ask the directory with these.
    #[must_use]
    pub const fn settings(&self) -> &SignInProviderSettings {
        &self.settings
    }

    /// The directory's own settings as they were when the sign-in began.
    #[must_use]
    pub const fn directory(&self) -> Option<&DirectorySettings> {
        match &self.settings.kind {
            ProviderKind::Directory(directory) => Some(directory),
            ProviderKind::OpenIdConnect { .. } => None,
        }
    }
}

/// What the directory said.
#[derive(Clone, Copy)]
pub enum DirectoryOutcome<'a> {
    /// The password is right: the entry's stable id is the subject, its one mail value (if it has
    /// exactly one) the email, and the issuer the tenant's `ldap:` one as the server read it.
    Verified(&'a ProviderIdentity),
    /// The person's fault, or something they should not learn more about: no such name, a wrong
    /// password, an account ended in the directory. Recorded as a failure.
    Refused,
    /// The directory could not be asked, or is set up wrongly. Recorded as nothing, so a directory
    /// that is down locks nobody out.
    Unavailable,
}

/// A session started through the tenant's directory, found by one of its refresh tokens, before
/// that token is exchanged: the server asks the directory whether the account is still there.
pub struct DirectorySession {
    pub(crate) principal: Principal,
    pub(crate) session_id: i64,
    /// The directory's stable id of the account, as the link holds it.
    pub subject: String,
    /// The tenant's `ldap:` issuer the account is linked under.
    pub issuer: String,
}

impl DirectorySession {
    /// The tenant it belongs to.
    #[must_use]
    pub const fn tenant(&self) -> TenantId {
        self.principal.tenant_id
    }
}

/// What [`crate::AuthService::refresh_unless_directory`] did.
#[derive(Debug)]
pub enum RefreshStep {
    /// The refresh token was exchanged, as [`crate::AuthService::refresh`] does.
    Refreshed(SessionTokens),
    /// The token belongs to a session started through the tenant's directory, and nothing was
    /// changed: the server asks the directory about the account, then refreshes or ends it.
    AskDirectory(DirectorySession),
}

impl fmt::Debug for BeginDirectorySignIn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BeginDirectorySignIn").finish_non_exhaustive()
    }
}

impl fmt::Debug for DirectoryAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectoryAttempt").field("tenant", &self.tenant).finish_non_exhaustive()
    }
}

impl fmt::Debug for DirectoryOutcome<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let word = match self {
            Self::Verified(_) => "Verified",
            Self::Refused => "Refused",
            Self::Unavailable => "Unavailable",
        };
        f.write_str(word)
    }
}

impl fmt::Debug for DirectorySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirectorySession")
            .field("tenant", &self.principal.tenant_id)
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::ids::UserId;

    #[test]
    fn each_word_reads_back() {
        for kind in DirectoryKind::ALL {
            assert_eq!(DirectoryKind::from_word(kind.as_str()), Some(kind));
        }
        for security in DirectorySecurity::ALL {
            assert_eq!(DirectorySecurity::from_word(security.as_str()), Some(security));
        }
        assert_eq!(DirectoryKind::from_word("Active Directory"), None);
        assert_eq!(DirectorySecurity::from_word("plain"), None);
        assert_eq!(DirectorySecurity::from_word("ldap"), None);
    }

    #[test]
    fn debug_shows_nobody() {
        let begin = BeginDirectorySignIn {
            user_name: "secret-name",
            client_address: Ipv4Addr::LOCALHOST.into(),
        };
        let settings = SignInProviderSettings {
            issuer: "ldap:dc=example,dc=com".to_owned(),
            secret_name: "example-ldap".to_owned(),
            label: "Example".to_owned(),
            password_sign_in: true,
            kind: ProviderKind::Directory(DirectorySettings {
                kind: DirectoryKind::OpenLdap,
                security: DirectorySecurity::StartTls,
                servers: vec!["ldap.example.com".to_owned()],
                base_dn: "dc=example,dc=com".to_owned(),
                bind_dn: "cn=erpcraft,dc=example,dc=com".to_owned(),
                ca_name: None,
            }),
        };
        let attempt = DirectoryAttempt {
            tenant: TenantId(1),
            id: 1,
            user_name: "secret-name".to_owned(),
            client_address: Ipv4Addr::LOCALHOST.into(),
            settings,
        };
        assert!(attempt.directory().is_some());
        let identity = ProviderIdentity {
            issuer: "ldap:dc=example,dc=com".to_owned(),
            subject: "secret-id".to_owned(),
            verified_email: Some("secret@example.com".to_owned()),
        };
        let session = DirectorySession {
            principal: Principal { tenant_id: TenantId(1), user_id: UserId(1) },
            session_id: 1,
            subject: "secret-id".to_owned(),
            issuer: "ldap:dc=example,dc=com".to_owned(),
        };
        let outcome = DirectoryOutcome::Verified(&identity);
        let shown = format!("{begin:?} {attempt:?} {outcome:?} {session:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
