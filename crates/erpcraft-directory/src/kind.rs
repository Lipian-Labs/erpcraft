// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectoryKind`] and [`Security`], and the words they are stored and typed as.

/// Which directory server it is: each finds people, names their stable id and records a closed
/// account in its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectoryKind {
    /// Microsoft Active Directory Domain Services.
    ActiveDirectory,
    /// OpenLDAP, with the password policy overlay for closed accounts.
    OpenLdap,
    /// FreeIPA (Red Hat Identity Management).
    FreeIpa,
    /// 389 Directory Server.
    Ds389,
}

impl DirectoryKind {
    /// Every kind, in the order they are offered.
    pub const ALL: [Self; 4] = [Self::ActiveDirectory, Self::OpenLdap, Self::FreeIpa, Self::Ds389];

    /// The word for the kind: `active-directory`, `openldap`, `freeipa` or `389ds`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ActiveDirectory => "active-directory",
            Self::OpenLdap => "openldap",
            Self::FreeIpa => "freeipa",
            Self::Ds389 => "389ds",
        }
    }

    /// The kind `word` names, as [`DirectoryKind::as_str`] writes it.
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == word)
    }
}

/// How the connection is encrypted. There is no plain connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Security {
    /// TLS from the first byte (`ldaps`, port 636 by default).
    Ldaps,
    /// A plain connection whose first and only plain request is StartTLS (port 389 by default).
    StartTls,
}

impl Security {
    /// The word for it: `ldaps` or `starttls`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ldaps => "ldaps",
            Self::StartTls => "starttls",
        }
    }

    /// The security `word` names, as [`Security::as_str`] writes it.
    pub fn from_word(word: &str) -> Option<Self> {
        [Self::Ldaps, Self::StartTls].into_iter().find(|security| security.as_str() == word)
    }

    /// The port used when a server is named without one.
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Ldaps => 636,
            Self::StartTls => 389,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_reads_back_as_its_kind() {
        for kind in DirectoryKind::ALL {
            assert_eq!(DirectoryKind::from_word(kind.as_str()), Some(kind));
        }
        for security in [Security::Ldaps, Security::StartTls] {
            assert_eq!(Security::from_word(security.as_str()), Some(security));
        }
        for word in ["", "ldap", "plain", "Active-Directory", "ad"] {
            assert_eq!(DirectoryKind::from_word(word), None, "{word}");
            assert_eq!(Security::from_word(word), None, "{word}");
        }
    }
}
