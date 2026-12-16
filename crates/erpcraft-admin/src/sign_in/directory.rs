// SPDX-License-Identifier: AGPL-3.0-only
//! `sign-in-directory set` and `check`: a tenant's LDAP directory (#103).
//!
//! - Setting one is one transaction as `erpcraft_owner`, as setting an OpenID Connect provider
//!   is: erpcraft-auth's `set_sign_in_directory_on`, then the same security events.
//! - Checking one changes nothing. It reads the settings in a transaction it rolls back, so no
//!   lock is held while the directory is asked; reads the service account's password and the CA
//!   certificates from the folder of secrets, as the server does; tries every server with
//!   erpcraft-directory's client; and, for a user name, reads which user of the tenant the account
//!   would sign in as (`directory_user.rs`), in a second transaction it rolls back too.

use std::path::Path;

use erpcraft_auth::{
    DirectoryKind as StoredKind, DirectorySecurity, DirectorySettings, NewSignInDirectory,
    ProviderKind, ProviderSet, is_directory_user_name,
};
use erpcraft_directory::{
    Access, CheckReport, Directory, DirectoryClient, DirectoryKind, Security, UserCheck,
    UserLookup, is_user_name,
};
use erpcraft_secrets::{read_certificates, read_secret};

use super::directory_user::{TenantUser, user_of};
use super::provider::audit_set;
use super::shared::{begin_in, commit, ready_service};
use crate::cli::{CheckRequest, DirectoryRequest};
use crate::error::AdminError;
use crate::operator::Admin;

/// What `check` found: the directory's report, and the tenant's user the account goes with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryCheck {
    /// Each server, and the person looked up.
    pub report: CheckReport,
    /// The tenant's user linked to the account, or else the one with its email, when a user name
    /// was given and there is one.
    pub tenant_user: Option<TenantUser>,
}

impl DirectoryCheck {
    /// Whether sign-in could work: a server works, and the person asked about, if any, could
    /// sign in to the directory and would be signed in as an enabled user of the tenant.
    pub fn can_sign_in(&self) -> bool {
        let has_user = self.report.user.is_none()
            || self.tenant_user.as_ref().is_some_and(TenantUser::can_sign_in);
        self.report.can_sign_in() && has_user
    }
}

/// Sets the directory `request` describes, in place of any provider the tenant had.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`] (a setting refused), [`AdminError::Audit`],
/// what the set-up check refuses, or [`AdminError::Database`]. Nothing is changed by any of them.
pub async fn set_directory(
    admin: &Admin,
    request: &DirectoryRequest,
) -> Result<ProviderSet, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, &request.tenant).await?;
    let new = NewSignInDirectory {
        kind: stored_kind(request.kind),
        security: stored_security(request.security),
        servers: &request.servers,
        base_dn: &request.base_dn,
        bind_dn: &request.bind_dn,
        secret_name: &request.secret_name,
        ca_name: request.ca_name.as_deref(),
        label: request.label.as_deref(),
    };
    let set =
        auth.set_sign_in_directory_on(&mut tx, (tenant, &new)).await.map_err(AdminError::Auth)?;
    audit_set(&mut tx, admin, (tenant, &set)).await?;
    commit(tx).await?;
    Ok(set)
}

/// Tries the tenant's directory, and looks `request.user` up if given. Writes nothing.
///
/// # Errors
/// [`AdminError::DirectoryUserName`] for a name sign-in would refuse unasked,
/// [`AdminError::SecretsDirMissing`], [`AdminError::Secret`], [`AdminError::NoDirectory`],
/// [`AdminError::DirectoryUnknown`], [`AdminError::UnknownTenant`], [`AdminError::Auth`], what
/// the set-up check refuses, or [`AdminError::Database`]. What the directory says is the report,
/// not an error.
pub async fn check_directory(
    admin: &Admin,
    request: &CheckRequest,
) -> Result<DirectoryCheck, AdminError> {
    let (report, issuer) = ask(admin, (&request.tenant, request.user.as_deref())).await?;
    let tenant_user = match &report.user {
        Some(UserCheck::Found(lookup)) => {
            let (mut tx, tenant) = begin_in(admin, &request.tenant).await?;
            let found = user_of(&mut tx, (tenant, &issuer), lookup).await?;
            tx.rollback().await.map_err(AdminError::database("rolling back"))?;
            found
        }
        _ => None,
    };
    Ok(DirectoryCheck { report, tenant_user })
}

/// One person's account in the tenant's directory.
pub(super) struct DirectoryAccount {
    /// The issuer its link is kept under.
    pub(super) issuer: String,
    /// Its stable id.
    pub(super) subject: String,
    /// What the directory says of it.
    pub(super) lookup: UserLookup,
}

/// The account `name` signs in to in `tenant`'s directory. Writes nothing.
///
/// # Errors
/// [`AdminError::DirectoryAccountNotFound`] unless the directory has exactly one entry for it, with
/// a stable id, or as [`check_directory`].
pub(super) async fn find_account(
    admin: &Admin,
    (tenant, name): (&str, &str),
) -> Result<DirectoryAccount, AdminError> {
    let (report, issuer) = ask(admin, (tenant, Some(name))).await?;
    let Some(UserCheck::Found(lookup)) = report.user else {
        return Err(AdminError::DirectoryAccountNotFound);
    };
    match lookup.stable_id.clone().filter(|_| lookup.entries == 1) {
        Some(subject) => Ok(DirectoryAccount { issuer, subject, lookup }),
        None => Err(AdminError::DirectoryAccountNotFound),
    }
}

/// What `tenant`'s directory says of itself and of `user`, and the issuer its links are kept under.
async fn ask(
    admin: &Admin,
    (tenant, user): (&str, Option<&str>),
) -> Result<(CheckReport, String), AdminError> {
    let is_usable = |name: &str| is_user_name(name) && is_directory_user_name(name);
    if user.is_some_and(|name| !is_usable(name)) {
        return Err(AdminError::DirectoryUserName);
    }
    let folder = admin.secrets_dir.as_deref().ok_or(AdminError::SecretsDirMissing)?;
    let Stored { settings, secret_name, issuer } = stored_directory(admin, tenant).await?;
    let directory = directory_of(&settings)?;
    let access = access_to(folder, (&secret_name, settings.ca_name.as_deref())).await?;
    Ok((DirectoryClient::new().check(&directory, &access, user).await, issuer))
}

/// A tenant's directory as it is stored.
struct Stored {
    settings: DirectorySettings,
    /// The name of its service account's secret.
    secret_name: String,
    /// What the links of its accounts are kept under.
    issuer: String,
}

/// The tenant's directory.
async fn stored_directory(admin: &Admin, tenant_name: &str) -> Result<Stored, AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant_name).await?;
    let stored = auth.sign_in_provider_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    let no_directory = || AdminError::NoDirectory(tenant_name.to_owned());
    let stored = stored.ok_or_else(no_directory)?;
    match stored.kind {
        ProviderKind::Directory(settings) => {
            Ok(Stored { settings, secret_name: stored.secret_name, issuer: stored.issuer })
        }
        ProviderKind::OpenIdConnect { .. } => Err(no_directory()),
    }
}

/// The stored settings as the client takes them. The two crates share the words, not the types.
fn directory_of(settings: &DirectorySettings) -> Result<Directory, AdminError> {
    let kind = DirectoryKind::from_word(settings.kind.as_str());
    let security = Security::from_word(settings.security.as_str());
    let (Some(kind), Some(security)) = (kind, security) else {
        return Err(AdminError::DirectoryUnknown);
    };
    Ok(Directory {
        kind,
        security,
        servers: settings.servers.clone(),
        base_dn: settings.base_dn.clone(),
        bind_dn: settings.bind_dn.clone(),
    })
}

/// The service account's password and the CA certificates, from `folder`.
async fn access_to(
    folder: &Path,
    (secret_name, ca_name): (&str, Option<&str>),
) -> Result<Access, AdminError> {
    let bind_password = read_secret(folder, secret_name).await.map_err(AdminError::Secret)?;
    let ca_pem = match ca_name {
        Some(name) => Some(read_certificates(folder, name).await.map_err(AdminError::Secret)?),
        None => None,
    };
    Ok(Access { bind_password, ca_pem })
}

/// erpcraft-auth's kind for the client's.
fn stored_kind(kind: DirectoryKind) -> StoredKind {
    match kind {
        DirectoryKind::ActiveDirectory => StoredKind::ActiveDirectory,
        DirectoryKind::OpenLdap => StoredKind::OpenLdap,
        DirectoryKind::FreeIpa => StoredKind::FreeIpa,
        DirectoryKind::Ds389 => StoredKind::Ds389,
    }
}

/// erpcraft-auth's security for the client's.
fn stored_security(security: Security) -> DirectorySecurity {
    match security {
        Security::Ldaps => DirectorySecurity::Ldaps,
        Security::StartTls => DirectorySecurity::StartTls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kinds_and_securities_keep_their_words_both_ways() {
        for kind in DirectoryKind::ALL {
            assert_eq!(stored_kind(kind).as_str(), kind.as_str());
        }
        for security in [Security::Ldaps, Security::StartTls] {
            assert_eq!(stored_security(security).as_str(), security.as_str());
        }
    }
}
