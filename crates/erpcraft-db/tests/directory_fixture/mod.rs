// SPDX-License-Identifier: AGPL-3.0-only
//! Shared by the two test binaries about signing in through a directory (`sign_in_directories`,
//! `directory_sign_in`): the provider fixture's database, with a directory as the tenant's
//! provider and the steps of a directory sign-in as the server takes them. The directory itself is
//! not here: the tests say what it answered.
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use std::net::IpAddr;

use erpcraft_auth::{
    AuthError, BeginDirectorySignIn, DirectoryAttempt, DirectoryKind, DirectoryOutcome,
    DirectorySecurity, NewSignInDirectory, ProviderIdentity, ProviderSet, SecondFactor,
    SessionTokens,
};

use crate::provider_fixture::{ADDRESS, Fixture, HERE};

/// The directory's base DN, as typed.
pub const BASE_DN: &str = "DC=Contoso,DC=com";
/// The issuer it makes.
pub const DIRECTORY_ISSUER: &str = "ldap:dc=contoso,dc=com";
/// Another base of the same directory.
pub const OTHER_BASE_DN: &str = "OU=Staff,DC=Contoso,DC=com";
/// The issuer that one makes.
pub const OTHER_DIRECTORY_ISSUER: &str = "ldap:ou=staff,dc=contoso,dc=com";
pub const BIND_DN: &str = "CN=erpcraft,OU=Service,DC=Contoso,DC=com";
/// The user name the fixture's user types: their account's name in the directory.
pub const USER_NAME: &str = "ana";
/// The directory's stable id of the user's account, and of another one.
pub const DIRECTORY_ID: &str = "6f1c0a52-3c1b-4e5f-9a7d-0b2c4d6e8f10";
pub const OTHER_DIRECTORY_ID: &str = "0d9e8f7a-6b5c-4d3e-2f1a-0b9c8d7e6f50";

/// The servers the fixture's directory has.
pub fn servers() -> Vec<String> {
    vec!["dc1.contoso.com".to_owned(), "dc2.contoso.com:3269".to_owned()]
}

/// A directory at `base_dn` with the fixture's other settings.
pub fn directory<'a>(servers: &'a [String], base_dn: &'a str) -> NewSignInDirectory<'a> {
    NewSignInDirectory {
        kind: DirectoryKind::ActiveDirectory,
        security: DirectorySecurity::Ldaps,
        servers,
        base_dn,
        bind_dn: BIND_DN,
        secret_name: "contoso-ldap",
        ca_name: None,
        label: Some("Contoso"),
    }
}

/// The account `id` at the fixture's directory, with `email` as its one mail value if there is one.
pub fn account(id: &str, email: Option<&str>) -> ProviderIdentity {
    ProviderIdentity {
        issuer: DIRECTORY_ISSUER.to_owned(),
        subject: id.to_owned(),
        verified_email: email.map(str::to_owned),
    }
}

impl Fixture {
    /// As [`Fixture::new`], with the directory at [`BASE_DN`] as the tenant's provider.
    pub async fn with_directory() -> Self {
        let f = Self::new().await;
        f.set_directory(&directory(&servers(), BASE_DN)).await.expect("set the directory");
        f
    }

    /// As [`Fixture::with_directory`], with linking open for the user for a week.
    pub async fn with_open_directory_link() -> Self {
        let f = Self::with_directory().await;
        f.open_link(f.user).await;
        f
    }

    /// Sets `new` as the tenant's provider in a transaction of its own, committed if it was set.
    pub async fn set_directory(
        &self,
        new: &NewSignInDirectory<'_>,
    ) -> Result<ProviderSet, AuthError> {
        let mut tx = self.owner_tx().await;
        let set = self.owner.set_sign_in_directory_on(&mut tx, (HERE, new)).await?;
        tx.commit().await.unwrap();
        Ok(set)
    }

    /// Begins a directory sign-in with `user_name` from [`ADDRESS`].
    pub async fn begin_directory(&self, user_name: &str) -> Result<DirectoryAttempt, AuthError> {
        self.begin_directory_from(user_name, ADDRESS).await
    }

    /// Begins a directory sign-in with `user_name` from `client_address`.
    pub async fn begin_directory_from(
        &self,
        user_name: &str,
        client_address: IpAddr,
    ) -> Result<DirectoryAttempt, AuthError> {
        let begin = BeginDirectorySignIn { user_name, client_address };
        self.app.begin_directory_sign_in(HERE, begin).await
    }

    /// A whole directory sign-in with `user_name`, the directory answering `outcome`.
    pub async fn directory_sign_in(
        &self,
        user_name: &str,
        outcome: DirectoryOutcome<'_>,
    ) -> Result<SessionTokens, AuthError> {
        let attempt = self.begin_directory(user_name).await?;
        self.app.finish_directory_sign_in(attempt, outcome, SecondFactor::NONE).await
    }

    /// A whole directory sign-in as the account `identity`, with [`USER_NAME`].
    pub async fn directory_sign_in_as(
        &self,
        identity: &ProviderIdentity,
    ) -> Result<SessionTokens, AuthError> {
        self.directory_sign_in(USER_NAME, DirectoryOutcome::Verified(identity)).await
    }

    /// The tenant's sign-in attempts as `(email, outcome)`, oldest first.
    pub async fn attempts(&self) -> Vec<(Option<String>, String)> {
        sqlx::query_as(
            "SELECT email::text, outcome::text FROM sign_in_attempts ORDER BY attempted_at, id",
        )
        .fetch_all(&self.db.pool)
        .await
        .unwrap()
    }
}
