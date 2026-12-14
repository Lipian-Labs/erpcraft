// SPDX-License-Identifier: AGPL-3.0-only
//! Which tenant a request is for. erpcraft-auth looks every token up within one tenant, so a
//! request with a token names its tenant too: by name, percent-encoded, in [`TENANT_HEADER`]
//! (sign-in names it in its body instead). A value that does not decode
//! ([`erpcraft_api::decode_tenant_name`]) and an unknown tenant are refused alike, as a refused
//! credential, saying no more. The name is compared with the stored one as it is, byte for byte.

use axum::http::HeaderMap;
use erpcraft_api::{TENANT_HEADER, decode_tenant_name};
use erpcraft_auth::TenantId;
use sqlx::postgres::PgPool;

use crate::respond::ServerError;

/// The longest tenant name (`tenants.name` is `varchar(140)`).
const MAX_TENANT_NAME_CHARS: usize = 140;

const FIND_TENANT: &str = "SELECT id FROM tenants WHERE name = $1";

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

/// The tenant's name `headers` carry in [`TENANT_HEADER`], decoded; `None` without the header,
/// for a value that is not a percent-encoded UTF-8 name, or for a name with white space at
/// either end.
pub(crate) fn tenant_name(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(TENANT_HEADER)?.to_str().ok()?;
    let name = decode_tenant_name(value).ok()?;
    // No stored name starts or ends with white space, and `find_tenant` trims what a person
    // typed at sign-in: a header is not typed, so `%20acme%20` must not pass for `acme`.
    (name.trim() == name).then_some(name)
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
    // A control character is in no stored name, and Postgres refuses a NUL in a text parameter:
    // such a name is an unknown tenant, never a database error.
    let unusable = name.is_empty()
        || name.chars().count() > MAX_TENANT_NAME_CHARS
        || name.chars().any(char::is_control);
    if unusable {
        return Ok(None);
    }
    let id: Option<i64> = sqlx::query_scalar(FIND_TENANT)
        .bind(name)
        .fetch_optional(pool)
        .await
        .map_err(ServerError::Database)?;
    Ok(id.map(TenantId))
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
        for value in ["%20acme", "acme%20", "%20acme%20", "acme%0A", "%C2%A0acme"] {
            assert_eq!(tenant_name(&with_tenant(value)), None, "{value}");
        }
        assert_eq!(tenant_name(&HeaderMap::new()), None);
    }
}
