// SPDX-License-Identifier: AGPL-3.0-only
//! `sign-in-directory set` and `check`: a tenant's LDAP directory (#103).
//!
//! - Setting one is one transaction as `erpcraft_owner`, as setting an OpenID Connect provider
//!   is: erpcraft-auth's `set_sign_in_directory_on`, then the same security events.
//! - Checking one changes nothing. It reads the settings in a transaction it rolls back, so no
//!   lock is held while the directory is asked; reads the service account's password and the CA
//!   certificates from the folder of secrets, as the server does; tries every server with
//!   erpcraft-directory's client; and, for a user name, reads whether a user of the tenant has
//!   the entry's email, in a second transaction it rolls back too.

use std::path::Path;

use erpcraft_auth::{
    DirectoryKind as StoredKind, DirectorySecurity, DirectorySettings, NewSignInDirectory,
    ProviderKind, ProviderSet,
};
use erpcraft_directory::{
    Access, CheckReport, Directory, DirectoryClient, DirectoryKind, Security, UserCheck,
};
use erpcraft_secrets::{read_certificates, read_secret};

use super::provider::audit_set;
use super::shared::{begin_in, commit, ready_service};
use crate::cli::{CheckRequest, DirectoryRequest};
use crate::error::AdminError;
use crate::operator::Admin;
use crate::user::parse_email;

/// The enabled flag and id of the user of tenant `$1` with email `$2`. Read only: no lock.
const FIND_USER_BY_EMAIL: &str =
    "SELECT id, enabled FROM \"user\" WHERE tenant_id = $1 AND email = $2";

/// What `check` found: the directory's report, and the tenant's user with the entry's email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryCheck {
    /// Each server, and the person looked up.
    pub report: CheckReport,
    /// The tenant's user whose email is the entry's, when a user name was given, the entry has
    /// one usable email and a user has it.
    pub tenant_user: Option<TenantUser>,
}

impl DirectoryCheck {
    /// Whether sign-in could work: a server works, and the person asked about, if any, could
    /// sign in to the directory and has an enabled user in the tenant.
    pub fn can_sign_in(&self) -> bool {
        let has_user = self.report.user.is_none()
            || self.tenant_user.as_ref().is_some_and(|user| user.is_enabled);
        self.report.can_sign_in() && has_user
    }
}

/// A user of the tenant, as `check` shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TenantUser {
    /// Their id.
    pub id: i64,
    /// Their email as stored.
    pub email: String,
    /// Whether they may sign in.
    pub is_enabled: bool,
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
/// [`AdminError::SecretsDirMissing`], [`AdminError::Secret`], [`AdminError::NoDirectory`],
/// [`AdminError::DirectoryUnknown`], [`AdminError::UnknownTenant`], [`AdminError::Auth`], what
/// the set-up check refuses, or [`AdminError::Database`]. What the directory says is the report,
/// not an error.
pub async fn check_directory(
    admin: &Admin,
    request: &CheckRequest,
) -> Result<DirectoryCheck, AdminError> {
    let folder = admin.secrets_dir.as_deref().ok_or(AdminError::SecretsDirMissing)?;
    let (settings, secret_name) = stored_directory(admin, &request.tenant).await?;
    let directory = directory_of(&settings)?;
    let access = access_to(folder, (&secret_name, settings.ca_name.as_deref())).await?;
    let report = DirectoryClient::new().check(&directory, &access, request.user.as_deref()).await;
    let tenant_user = match entry_email(&report) {
        Some(email) => user_with_email(admin, (&request.tenant, email)).await?,
        None => None,
    };
    Ok(DirectoryCheck { report, tenant_user })
}

/// The tenant's directory settings and the name of its service account's secret.
async fn stored_directory(
    admin: &Admin,
    tenant_name: &str,
) -> Result<(DirectorySettings, String), AdminError> {
    let auth = ready_service(admin).await?;
    let (mut tx, tenant) = begin_in(admin, tenant_name).await?;
    let stored = auth.sign_in_provider_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    let no_directory = || AdminError::NoDirectory(tenant_name.to_owned());
    let stored = stored.ok_or_else(no_directory)?;
    match stored.kind {
        ProviderKind::Directory(settings) => Ok((settings, stored.secret_name)),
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

/// The entry's one usable email, when a person was looked up and has one.
fn entry_email(report: &CheckReport) -> Option<&str> {
    match &report.user {
        Some(UserCheck::Found(lookup)) => lookup.email.as_deref(),
        _ => None,
    }
}

/// The user of the tenant named `tenant_name` whose email is `email`, if there is one.
async fn user_with_email(
    admin: &Admin,
    (tenant_name, email): (&str, &str),
) -> Result<Option<TenantUser>, AdminError> {
    // An address the users' table could not hold belongs to no user.
    let Ok(email) = parse_email(email) else {
        return Ok(None);
    };
    let (mut tx, tenant) = begin_in(admin, tenant_name).await?;
    let found: Option<(i64, bool)> = sqlx::query_as(FIND_USER_BY_EMAIL)
        .bind(tenant.0)
        .bind(email.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(AdminError::database("finding the user with the entry's email"))?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(found.map(|(id, is_enabled)| TenantUser {
        id,
        email: email.as_str().to_owned(),
        is_enabled,
    }))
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
