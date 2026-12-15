// SPDX-License-Identifier: AGPL-3.0-only
//! Making, listing and revoking agent keys, acting as `erpcraft_owner`: the only role that may, so
//! nobody who reaches the application can give themself a key or let an agent write.
//!
//! - Making a key is one transaction: the user is found and their row locked (so they are not
//!   disabled before the commit), erpcraft-auth's `create_agent_key_on` stores the key's hash, and
//!   erpcraft-audit writes the security event. A disabled user is refused: their key would be.
//! - Revoking is one transaction too: `revoke_agent_key_on`, then the event. A key revoked already
//!   is left alone and no event is written, as disabling a disabled user writes none.
//! - The key's text leaves this module only in [`MadeAgentKey::key`], whose `Debug` prints none
//!   of it, for the one line that shows it.

use std::sync::Arc;

use erpcraft_audit::{AgentKeyChange, AgentKeyEvent, record_agent_key_by_operator};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::token::IssuedToken;
use erpcraft_auth::{
    AgentKeyId, AgentKeyOptions, AuthError, AuthService, StoredAgentKey, TenantId,
};
use sqlx::PgConnection;
use sqlx::postgres::PgPool;

use crate::cli::{AgentKeyRef, NewAgentKeyRequest};
use crate::error::AdminError;
use crate::operator::Admin;
use crate::owner::{begin_as_owner, check_set_up};
use crate::tenant::find_tenant;
use crate::user::{UserAccount, find_user, parse_email};

/// A key `agent-key create` made.
#[derive(Debug)]
pub struct MadeAgentKey {
    /// The key's id.
    pub id: i64,
    /// The user it acts as.
    pub user: UserAccount,
    /// The key itself, to be shown once.
    pub key: IssuedToken,
}

/// What `agent-key revoke` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedKey {
    /// The key's label.
    pub label: String,
    /// `false` when the key was revoked already, and nothing was written.
    pub changed: bool,
}

/// Makes the agent key `request` asks for.
///
/// # Errors
/// [`AdminError::Auth`] (an email that is not one, a refused label), [`AdminError::UnknownTenant`],
/// [`AdminError::UnknownUser`], [`AdminError::UserDisabled`], [`AdminError::Audit`], what the
/// set-up check refuses, or [`AdminError::Database`]. Nothing is changed by any of them.
pub async fn create_agent_key(
    admin: &Admin,
    request: &NewAgentKeyRequest,
) -> Result<MadeAgentKey, AdminError> {
    let email = parse_email(&request.user.email)?;
    check_set_up(&admin.pool).await?;
    let auth = auth_service(&admin.pool)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let found = find_user(&mut tx, (&request.user, &email)).await?;
    if !found.is_enabled {
        let (tenant, email) = (request.user.tenant.clone(), email.as_str().to_owned());
        return Err(AdminError::UserDisabled { tenant, email });
    }
    let options = AgentKeyOptions { label: &request.label, may_write: request.may_write };
    let owner = (found.tenant, found.user);
    let made = auth.create_agent_key_on(&mut tx, owner, options).await.map_err(AdminError::Auth)?;
    let event = AgentKeyEvent {
        tenant: found.tenant,
        user: found.user,
        key: made.id,
        change: AgentKeyChange::Created,
    };
    audit(&mut tx, admin, &event).await?;
    tx.commit().await.map_err(AdminError::database("committing the agent key"))?;
    Ok(MadeAgentKey { id: made.id.0, user: found.account(&email), key: made.key })
}

/// Every agent key of the tenant named `tenant`, revoked ones too, by id.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::Auth`], what the set-up check refuses, or
/// [`AdminError::Database`].
pub async fn list_agent_keys(
    admin: &Admin,
    tenant: &str,
) -> Result<Vec<StoredAgentKey>, AdminError> {
    check_set_up(&admin.pool).await?;
    let auth = auth_service(&admin.pool)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let tenant = TenantId(find_tenant(&mut tx, tenant).await?);
    let keys = auth.list_agent_keys_on(&mut tx, tenant).await.map_err(AdminError::Auth)?;
    tx.rollback().await.map_err(AdminError::database("rolling back"))?;
    Ok(keys)
}

/// Revokes the agent key `named` names.
///
/// # Errors
/// [`AdminError::UnknownTenant`], [`AdminError::UnknownAgentKey`], [`AdminError::Auth`],
/// [`AdminError::Audit`], what the set-up check refuses, or [`AdminError::Database`].
pub async fn revoke_agent_key(
    admin: &Admin,
    named: &AgentKeyRef,
) -> Result<RevokedKey, AdminError> {
    check_set_up(&admin.pool).await?;
    let auth = auth_service(&admin.pool)?;
    let mut tx = begin_as_owner(&admin.pool).await?;
    let tenant = TenantId(find_tenant(&mut tx, &named.tenant).await?);
    let key = AgentKeyId(named.id);
    let revoked = match auth.revoke_agent_key_on(&mut tx, (tenant, key)).await {
        Ok(revoked) => revoked,
        Err(AuthError::NotFound) => {
            let (tenant, id) = (named.tenant.clone(), named.id);
            return Err(AdminError::UnknownAgentKey { tenant, id });
        }
        Err(error) => return Err(AdminError::Auth(error)),
    };
    if revoked.changed {
        let change = AgentKeyChange::Revoked;
        let event = AgentKeyEvent { tenant, user: revoked.user, key, change };
        audit(&mut tx, admin, &event).await?;
    }
    tx.commit().await.map_err(AdminError::database("committing the revocation"))?;
    Ok(RevokedKey { label: revoked.label, changed: revoked.changed })
}

fn auth_service(pool: &PgPool) -> Result<AuthService, AdminError> {
    AuthService::new(pool.clone(), Arc::new(SystemClock)).map_err(AdminError::Auth)
}

async fn audit(
    conn: &mut PgConnection,
    admin: &Admin,
    event: &AgentKeyEvent,
) -> Result<(), AdminError> {
    record_agent_key_by_operator(conn, event, &admin.operator).await.map_err(AdminError::Audit)
}
