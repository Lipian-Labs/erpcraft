// SPDX-License-Identifier: AGPL-3.0-only
//! What a tenant's name may be. People sign in by it (the sign-in names the tenant, and every
//! request with a token carries it in `x-tenant`), so it is refused rather than trimmed or
//! changed: what is stored is what was typed, and the server compares names byte for byte, with
//! no Unicode normalisation.
//!
//! Any script is taken (`Société Générale`, `東京`): the header carries the name percent-encoded
//! (`erpcraft_api::encode_tenant_name`), so it holds any character. Refused are names nobody
//! could type back: empty, white space at either end, a control character, or one of the few
//! invisible characters that have no place in a typed name and would make two names look the
//! same (`is_invisible_format`). A no-break space inside a name is taken, and so are the
//! zero-width joiner and non-joiner, which some scripts and emoji need.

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
    if name.chars().any(is_invisible_format) {
        return Err(AdminError::InvalidTenantName(
            "holds an invisible character (a zero-width space, a soft hyphen, a byte-order mark \
             or a bidirectional control) that nobody could type back",
        ));
    }
    if name.chars().count() > MAX_TENANT_NAME_CHARS {
        return Err(AdminError::InvalidTenantName("is longer than 140 characters"));
    }
    Ok(())
}

/// An invisible formatting character with no place in a name a person types: the soft hyphen,
/// the zero-width space, the word joiner, the byte-order mark, and the bidirectional marks,
/// embeddings, overrides and isolates (which can also make a name display as another). The
/// zero-width joiner and non-joiner (U+200C, U+200D) are not among them.
fn is_invisible_format(character: char) -> bool {
    matches!(
        character,
        '\u{AD}'
            | '\u{61C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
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
        assert_eq!(refusal("O'Brien & Sons (UK) #2"), None);
        assert_eq!(refusal(&"a".repeat(MAX_TENANT_NAME_CHARS)), None);
    }

    #[test]
    fn names_beyond_ascii_are_taken() {
        for name in ["Société Générale", "東京", "Acme\u{a0}Ltd", "50% + 1/2", "\u{1F600}"] {
            assert_eq!(refusal(name), None, "{name}");
        }
        // Persian writes the zero-width non-joiner inside words.
        assert_eq!(refusal("می\u{200C}خواهم"), None);
        // The longest name counts characters, not bytes: 140 of four bytes each.
        assert_eq!(refusal(&"\u{1F600}".repeat(MAX_TENANT_NAME_CHARS)), None);
    }

    #[test]
    fn names_people_could_not_type_back_are_refused() {
        assert_eq!(refusal(""), Some("is empty"));
        assert_eq!(refusal(" Acme"), Some("starts or ends with white space"));
        assert_eq!(refusal("Acme\n"), Some("starts or ends with white space"));
        assert_eq!(refusal("Acme\u{a0}"), Some("starts or ends with white space"));
        assert_eq!(refusal("Ac\u{7}me"), Some("holds a control character"));
        assert_eq!(refusal("Ac\u{85}me"), Some("holds a control character"));
        let long = "a".repeat(MAX_TENANT_NAME_CHARS.saturating_add(1));
        assert_eq!(refusal(&long), Some("is longer than 140 characters"));
    }

    #[test]
    fn invisible_characters_are_refused() {
        let invisible = ["Acme\u{200B}", "\u{FEFF}Acme", "Ac\u{AD}me", "Acme \u{202E}dtL"];
        for name in invisible.into_iter().chain(["A\u{2066}b", "A\u{200F}b"]) {
            let reason = refusal(name).unwrap_or_default();
            assert!(reason.contains("invisible character"), "{name:?}: {reason}");
        }
    }
}
