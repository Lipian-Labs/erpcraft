// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's provider as the tables hold it: its row in `sign_in_providers` and, for a directory,
//! its row in `sign_in_directories`, read together and written together.
//!
//! The two rows must go together at commit (`sign_in_directories_match` in
//! `20261226090000_sign_in_directories.sql`); the writes here keep them so inside one transaction:
//! the provider's row first, then the directory's written or removed.

use sqlx::PgConnection;

use super::types::{ProviderKind, SignInProviderSettings, SubjectClaim};
use crate::directory::{DirectoryKind, DirectorySecurity, DirectorySettings};
use crate::error::AuthError;
use crate::ids::TenantId;

/// The provider of tenant `$1` and its directory, if it has one.
const READ: &str = "SELECT p.kind::text, p.issuer::text, p.client_id::text, p.secret_name::text, \
            p.label::text, p.subject_claim::text, p.password_sign_in, \
            d.kind::text, d.security::text, d.servers, d.base_dn::text, d.bind_dn::text, \
            d.ca_name::text \
       FROM sign_in_providers AS p \
       LEFT JOIN sign_in_directories AS d ON d.tenant_id = p.tenant_id \
      WHERE p.tenant_id = $1";

/// Locks tenant `$1`'s provider row against every sign-in and every other change. A statement of its
/// own: at read committed, one that both waited for this lock and joined the directory's row would
/// give the provider as the change it waited for left it and the directory as it was before.
const LOCK_FOR_UPDATE: &str = "SELECT FROM sign_in_providers WHERE tenant_id = $1 FOR UPDATE";

/// A directory's issuer: `ldap:` and its base DN `$1` through the `lower()` the table's check uses.
const DIRECTORY_ISSUER: &str = "SELECT 'ldap:' || lower($1::text)";

const INSERT: &str = "INSERT INTO sign_in_providers \
       (tenant_id, kind, issuer, client_id, secret_name, label, subject_claim) \
     VALUES ($1, $2, $3, $4, $5, $6, $7)";

const UPDATE: &str = "UPDATE sign_in_providers \
        SET kind = $2, issuer = $3, client_id = $4, secret_name = $5, label = $6, \
            subject_claim = $7 \
      WHERE tenant_id = $1";

const UPSERT_DIRECTORY: &str = "INSERT INTO sign_in_directories \
       (tenant_id, kind, security, servers, base_dn, bind_dn, ca_name) \
     VALUES ($1, $2, $3, $4, $5, $6, $7) \
     ON CONFLICT (tenant_id) DO UPDATE \
        SET kind = EXCLUDED.kind, security = EXCLUDED.security, servers = EXCLUDED.servers, \
            base_dn = EXCLUDED.base_dn, bind_dn = EXCLUDED.bind_dn, ca_name = EXCLUDED.ca_name";

const DELETE_DIRECTORY: &str = "DELETE FROM sign_in_directories WHERE tenant_id = $1";

/// A row of [`READ`]: the provider's seven columns, then the directory's six.
type SettingsRow = (
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    bool,
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Whether a read locks the provider's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lock {
    /// A plain read.
    None,
    /// `FOR UPDATE`: the owner's writes.
    ForUpdate,
}

/// What [`INSERT`] or [`UPDATE`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Write {
    Insert,
    Update,
}

/// `tenant`'s provider, or `None` when it has none.
///
/// # Errors
/// [`AuthError::Database`], also for a row the tables' checks should have refused.
pub(super) async fn read_settings(
    conn: &mut PgConnection,
    (tenant, lock): (TenantId, Lock),
) -> Result<Option<SignInProviderSettings>, AuthError> {
    if lock == Lock::ForUpdate {
        let locked = sqlx::query(LOCK_FOR_UPDATE).bind(tenant.0).fetch_optional(&mut *conn).await?;
        if locked.is_none() {
            // One committed since is not locked, so it is not read either: the caller's insert
            // then fails on it instead of changing settings it never saw.
            return Ok(None);
        }
    }
    let row: Option<SettingsRow> = sqlx::query_as(READ).bind(tenant.0).fetch_optional(conn).await?;
    row.map(settings_of).transpose()
}

/// `tenant`'s provider, its row locked for update until the caller's transaction ends.
///
/// # Errors
/// As [`read_settings`].
pub(crate) async fn read_settings_for_update(
    conn: &mut PgConnection,
    tenant: TenantId,
) -> Result<Option<SignInProviderSettings>, AuthError> {
    read_settings(conn, (tenant, Lock::ForUpdate)).await
}

/// The issuer of a directory whose base DN is `base_dn`.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn directory_issuer(
    conn: &mut PgConnection,
    base_dn: &str,
) -> Result<String, AuthError> {
    Ok(sqlx::query_scalar(DIRECTORY_ISSUER).bind(base_dn).fetch_one(conn).await?)
}

/// Writes `tenant`'s provider row, but for the password rule, and its directory row: written for a
/// directory, removed for any other kind.
///
/// # Errors
/// [`AuthError::Database`].
pub(super) async fn write_settings(
    conn: &mut PgConnection,
    (tenant, write): (TenantId, Write),
    settings: &SignInProviderSettings,
) -> Result<(), AuthError> {
    let statement = match write {
        Write::Insert => INSERT,
        Write::Update => UPDATE,
    };
    let (client_id, claim) = match &settings.kind {
        ProviderKind::OpenIdConnect { client_id, subject_claim } => {
            (Some(client_id.as_str()), Some(subject_claim.as_str()))
        }
        ProviderKind::Directory(_) => (None, None),
    };
    sqlx::query(statement)
        .bind(tenant.0)
        .bind(settings.kind.as_str())
        .bind(&settings.issuer)
        .bind(client_id)
        .bind(&settings.secret_name)
        .bind(&settings.label)
        .bind(claim)
        .execute(&mut *conn)
        .await?;
    match &settings.kind {
        ProviderKind::Directory(directory) => write_directory(conn, tenant, directory).await,
        ProviderKind::OpenIdConnect { .. } => remove_directory(conn, tenant).await,
    }
}

/// Removes `tenant`'s directory row, if it has one.
///
/// # Errors
/// [`AuthError::Database`].
pub(super) async fn remove_directory(
    conn: &mut PgConnection,
    tenant: TenantId,
) -> Result<(), AuthError> {
    sqlx::query(DELETE_DIRECTORY).bind(tenant.0).execute(conn).await?;
    Ok(())
}

async fn write_directory(
    conn: &mut PgConnection,
    tenant: TenantId,
    directory: &DirectorySettings,
) -> Result<(), AuthError> {
    sqlx::query(UPSERT_DIRECTORY)
        .bind(tenant.0)
        .bind(directory.kind.as_str())
        .bind(directory.security.as_str())
        .bind(&directory.servers)
        .bind(&directory.base_dn)
        .bind(&directory.bind_dn)
        .bind(directory.ca_name.as_deref())
        .execute(conn)
        .await?;
    Ok(())
}

fn settings_of(row: SettingsRow) -> Result<SignInProviderSettings, AuthError> {
    let (
        kind,
        issuer,
        client_id,
        secret_name,
        label,
        claim,
        password_sign_in,
        directory_kind,
        security,
        servers,
        base_dn,
        bind_dn,
        ca_name,
    ) = row;
    let directory = (directory_kind, security, servers, base_dn, bind_dn, ca_name);
    let kind = match (kind.as_str(), client_id, claim) {
        ("oidc", Some(client_id), Some(claim)) => {
            let subject_claim = SubjectClaim::from_column(&claim);
            ProviderKind::OpenIdConnect { client_id, subject_claim }
        }
        ("ldap", None, None) => ProviderKind::Directory(directory_of(directory)?),
        _ => return Err(unreadable("a provider's kind and its settings do not go together")),
    };
    Ok(SignInProviderSettings { issuer, secret_name, label, password_sign_in, kind })
}

/// The directory columns of a row.
type DirectoryColumns = (
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn directory_of(
    (kind, security, servers, base_dn, bind_dn, ca_name): DirectoryColumns,
) -> Result<DirectorySettings, AuthError> {
    let missing = || unreadable("a directory provider has no directory settings");
    let kind = kind.as_deref().and_then(DirectoryKind::from_word).ok_or_else(missing)?;
    let security =
        security.as_deref().and_then(DirectorySecurity::from_word).ok_or_else(missing)?;
    Ok(DirectorySettings {
        kind,
        security,
        servers: servers.ok_or_else(missing)?,
        base_dn: base_dn.ok_or_else(missing)?,
        bind_dn: bind_dn.ok_or_else(missing)?,
        ca_name,
    })
}

/// A row the tables' checks should have refused, as a database error.
fn unreadable(what: &'static str) -> AuthError {
    AuthError::Database(sqlx::Error::Decode(what.into()))
}
