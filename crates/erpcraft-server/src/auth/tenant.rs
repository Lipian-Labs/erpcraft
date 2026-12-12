// SPDX-License-Identifier: AGPL-3.0-only
//! Which tenant a request is for. erpcraft-auth looks every token up within one tenant, so a
//! request with a token names its tenant too: by name, in [`TENANT_HEADER`] (sign-in names it in
//! its body instead). An unknown tenant is refused as a refused credential, saying no more.

use axum::http::HeaderMap;
use erpcraft_api::TENANT_HEADER;
use erpcraft_auth::TenantId;
use sqlx::postgres::PgPool;

use crate::respond::ServerError;

/// The longest tenant name (`tenants.name` is `varchar(140)`).
const MAX_TENANT_NAME_CHARS: usize = 140;

const FIND_TENANT: &str = "SELECT id FROM tenants WHERE name = $1";

/// The tenant `headers` name.
///
/// # Errors
/// [`ServerError::Unauthenticated`] if none is named or no tenant has the name, or
/// [`ServerError::Database`].
pub(crate) async fn tenant_from_headers(
    pool: &PgPool,
    headers: &HeaderMap,
) -> Result<TenantId, ServerError> {
    let name = tenant_name(headers).ok_or(ServerError::Unauthenticated)?;
    find_tenant(pool, name).await?.ok_or(ServerError::Unauthenticated)
}

/// The tenant's name `headers` carry in [`TENANT_HEADER`], if any.
pub(crate) fn tenant_name(headers: &HeaderMap) -> Option<&str> {
    headers.get(TENANT_HEADER).and_then(|value| value.to_str().ok())
}

/// The tenant named `name`, if there is one.
///
/// # Errors
/// [`ServerError::Database`].
pub(crate) async fn find_tenant(
    pool: &PgPool,
    name: &str,
) -> Result<Option<TenantId>, ServerError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_TENANT_NAME_CHARS {
        return Ok(None);
    }
    let id: Option<i64> = sqlx::query_scalar(FIND_TENANT)
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(ServerError::Database)?;
    Ok(id.map(TenantId))
}
