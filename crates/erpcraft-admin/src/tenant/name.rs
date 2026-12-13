// SPDX-License-Identifier: AGPL-3.0-only
//! What a tenant's name may be. People sign in by it (the sign-in names the tenant, and every
//! request with a token carries it in `x-tenant`), so it is refused rather than trimmed or
//! changed: what is stored is what was typed.

use crate::error::AdminError;

/// The longest name, in characters: `tenants.name` is `VARCHAR(140)`.
pub const MAX_TENANT_NAME_CHARS: usize = 140;

/// Checks a new tenant's name.
///
/// # Errors
/// [`AdminError::InvalidTenantName`] saying why.
pub fn check_tenant_name(name: &str) -> Result<(), AdminError> {
    if name.is_empty() {
        return Err(AdminError::InvalidTenantName("is empty"));
    }
    if name.trim() != name {
        return Err(AdminError::InvalidTenantName("starts or ends with white space"));
    }
    if name.chars().any(char::is_control) {
        return Err(AdminError::InvalidTenantName("holds a control character"));
    }
    if name.chars().count() > MAX_TENANT_NAME_CHARS {
        return Err(AdminError::InvalidTenantName("is longer than 140 characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(name: &str) -> Option<&'static str> {
        match check_tenant_name(name) {
            Err(AdminError::InvalidTenantName(reason)) => Some(reason),
            Err(other) => panic!("unexpected error {other:?}"),
            Ok(()) => None,
        }
    }

    #[test]
    fn ordinary_names_are_taken() {
        assert_eq!(refusal("Acme Ltd"), None);
        assert_eq!(refusal("Société Générale"), None);
        assert_eq!(refusal(&"é".repeat(MAX_TENANT_NAME_CHARS)), None);
    }

    #[test]
    fn names_people_could_not_type_back_are_refused() {
        assert_eq!(refusal(""), Some("is empty"));
        assert_eq!(refusal(" Acme"), Some("starts or ends with white space"));
        assert_eq!(refusal("Acme\n"), Some("starts or ends with white space"));
        assert_eq!(refusal("Ac\u{7}me"), Some("holds a control character"));
        let long = "a".repeat(MAX_TENANT_NAME_CHARS.saturating_add(1));
        assert_eq!(refusal(&long), Some("is longer than 140 characters"));
    }
}
