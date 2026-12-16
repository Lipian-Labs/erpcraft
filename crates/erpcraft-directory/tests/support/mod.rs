// SPDX-License-Identifier: AGPL-3.0-only
//! What every test file of this crate shares: the directory settings for a fake, and a client
//! with short time limits.
// Each test binary uses only part of this module.
#![allow(dead_code)]

use std::time::Duration;

use erpcraft_directory::{Access, Directory, DirectoryClient, DirectoryKind, Limits, Security};
use erpcraft_secrets::Secret;

use crate::common::{FakeDirectory, FakeKind};

/// Ana's GUID as Microsoft writes it, and Bo's.
pub const ANA_ID: &str = "9c7c7c2b-7613-4c4d-b59b-c73ad5496e0e";
pub const BO_ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
pub const ANA_PASSWORD: &str = "Correct horse 1";

/// The directory kind a fake plays.
pub fn kind_of(kind: FakeKind) -> DirectoryKind {
    match kind {
        FakeKind::ActiveDirectory => DirectoryKind::ActiveDirectory,
        FakeKind::OpenLdap => DirectoryKind::OpenLdap,
        FakeKind::Ds389 => DirectoryKind::Ds389,
    }
}

/// A directory of `kind` with `servers`, and the fake's base and service account.
pub fn directory(kind: FakeKind, security: Security, servers: Vec<String>) -> Directory {
    Directory {
        kind: kind_of(kind),
        security,
        servers,
        base_dn: FakeDirectory::BASE_DN.to_owned(),
        bind_dn: FakeDirectory::BIND_DN.to_owned(),
    }
}

/// The service account's password, and `ca_pem` as the only CA trusted.
pub fn access(ca_pem: Vec<u8>) -> Access {
    Access {
        bind_password: Secret::new(FakeDirectory::BIND_PASSWORD.to_owned()),
        ca_pem: Some(ca_pem),
    }
}

/// A client whose limits keep a failing test short.
pub fn client() -> DirectoryClient {
    DirectoryClient::with_limits(Limits {
        connect: Duration::from_secs(3),
        operation: Duration::from_secs(3),
        total: Duration::from_secs(9),
    })
}

/// A client with limits short enough to wait out a server that never answers.
pub fn impatient_client() -> DirectoryClient {
    DirectoryClient::with_limits(Limits {
        connect: Duration::from_millis(400),
        operation: Duration::from_millis(400),
        total: Duration::from_secs(3),
    })
}
