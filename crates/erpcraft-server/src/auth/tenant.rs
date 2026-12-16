// SPDX-License-Identifier: AGPL-3.0-only
//! Which tenant a request is for. erpcraft-auth looks every token up within one tenant, so a
//! request with a token names its tenant too: by name, percent-encoded, in [`TENANT_HEADER`]
//! (sign-in names it in its body instead). A value that does not decode
//! ([`erpcraft_api::decode_tenant_name`]) and an unknown tenant are refused alike, as a refused
//! credential, saying no more. The name is compared with the stored one as it is, byte for byte.
//!
//! The name is looked up before any tenant is known, so not in `tenants` itself, which row-level
//! security (#21) hides from a transaction that set no tenant, but through `tenant_id_by_name`, a
//! function of the tables' owner that gives one id, or none, for one name.

use axum::http::HeaderMap;
use erpcraft_api::{TENANT_HEADER, decode_tenant_name};
use erpcraft_auth::TenantId;
use sqlx::postgres::PgPool;

use crate::respond::ServerError;

/// The longest tenant name (`tenants.name` is `varchar(140)`).
const MAX_TENANT_NAME_CHARS: usize = 140;

/// One row: the id, or `NULL` for a name no tenant has.
const FIND_TENANT: &str = "SELECT tenant_id_by_name($1)";

/// The tenant `headers` name.
///
/// # Errors
/// [`ServerError::Unauthenticated`] if none is named, the header does not decode or no tenant
/// has the name, or [`ServerError::Database`].
pub(crate) async fn tenant_from_headers(
    pool: &PgPool,
    headers: &HeaderMap,
) -> Result<TenantId, ServerError> {
    let name = tenant_name(headers).ok_or(ServerError::Unauthenticated)?;
    find_tenant(pool, &name).await?.ok_or(ServerError::Unauthenticated)
}

/// The tenant's name `headers` carry in [`TENANT_HEADER`], decoded; `None` without the header
/// or for a value that is not a percent-encoded UTF-8 name.
pub(crate) fn tenant_name(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(TENANT_HEADER)?.to_str().ok()?;
    decode_tenant_name(value).ok()
}

/// The tenant named `name`, if there is one.
///
/// # Errors
/// [`ServerError::Database`].
pub(crate) async fn find_tenant(
    pool: &PgPool,
    name: &str,
) -> Result<Option<TenantId>, ServerError> {
    if !could_be_stored(name) {
        return Ok(None);
    }
    let id: Option<i64> = sqlx::query_scalar(FIND_TENANT)
        .bind(name)
        .fetch_one(pool)
        .await
        .map_err(ServerError::Database)?;
    Ok(id.map(TenantId))
}

/// Whether a tenant could be stored under `name`. No stored name is empty, longer than the
/// column, padded with white space or holds a control character (Postgres refuses a NUL in a
/// text parameter), so any such name is an unknown tenant, never a database error. The name is
/// not trimmed: sign-in and the requests after it must name the tenant by the same bytes, or a
/// session issued for ` acme ` could not be used, refreshed or signed out.
fn could_be_stored(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.chars().count() <= MAX_TENANT_NAME_CHARS
        && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn with_tenant(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(TENANT_HEADER, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn the_header_is_read_percent_decoded() {
        let name = tenant_name(&with_tenant("Soci%C3%A9t%C3%A9%20G%C3%A9n%C3%A9rale"));
        assert_eq!(name.as_deref(), Some("Société Générale"));
        assert_eq!(tenant_name(&with_tenant("acme")).as_deref(), Some("acme"));
    }

    #[test]
    fn a_value_that_does_not_decode_names_no_tenant() {
        for value in ["Test tenant", "%", "%zz", "%FF"] {
            assert_eq!(tenant_name(&with_tenant(value)), None, "{value}");
        }
        assert_eq!(tenant_name(&HeaderMap::new()), None);
    }

    #[test]
    fn only_a_name_that_could_be_stored_is_looked_up() {
        for name in
            ["acme", "Société Générale", "Acme\u{a0}Ltd", &"a".repeat(MAX_TENANT_NAME_CHARS)]
        {
            assert!(could_be_stored(name), "{name:?}");
        }
        let long = "a".repeat(MAX_TENANT_NAME_CHARS.saturating_add(1));
        for name in ["", " acme", "acme ", "acme\n", "\u{a0}acme", "ac\0me", "ac\u{85}me", &long] {
            assert!(!could_be_stored(name), "{name:?}");
        }
    }
}
