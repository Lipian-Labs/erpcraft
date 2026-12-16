// SPDX-License-Identifier: AGPL-3.0-only
//! What a directory is ([`Directory`]), what opens it ([`Access`]) and what a person types
//! ([`Credentials`]).

use std::fmt;

use erpcraft_secrets::Secret;

use crate::kind::{DirectoryKind, Security};

/// A tenant's directory, as an administrator set it up. None of it is secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    /// Which directory server it is.
    pub kind: DirectoryKind,
    /// LDAPS or StartTLS.
    pub security: Security,
    /// `host` or `host:port`, tried in this order.
    pub servers: Vec<String>,
    /// Where people are looked for: the search covers this entry and everything below it.
    pub base_dn: String,
    /// The read-only service account that looks people up.
    pub bind_dn: String,
}

/// What opens the directory: read from the folder of secrets each time.
pub struct Access {
    /// The service account's password.
    pub bind_password: Secret,
    /// The CA certificates (PEM) the servers' certificates must chain to. When given, they are
    /// the only ones trusted for this directory; when not, the system's are.
    pub ca_pem: Option<Vec<u8>>,
}

impl fmt::Debug for Access {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Access")
            .field("bind_password", &self.bind_password)
            .field("ca_pem", &self.ca_pem.as_ref().map(|_| "<certificates>"))
            .finish()
    }
}

/// What the person typed. It holds a password, so it has no `Debug`.
#[derive(Clone, Copy)]
pub struct Credentials<'a> {
    /// The directory's user name, as typed.
    pub user_name: &'a str,
    /// The password, as typed.
    pub password: &'a Secret,
}
