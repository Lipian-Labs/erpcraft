// SPDX-License-Identifier: AGPL-3.0-only
//! The key a typed directory name is limited by: one person typing their name in another way must
//! not get more guesses.
//!
//! Trimmed and in lower case, as an email is (`crate::user::Email`), so `ana@example.com` typed as
//! an Active Directory user principal name and as an ERPCraft email share one limit. `DOMAIN\name`
//! counts as `name`: Active Directory takes both for one account, so `ACME\ana`, `acme\ana` and
//! `ana` are one key. The directory is still asked with the name as typed.

/// The longest key `sign_in_attempts.email` and `directory_sign_ins.user_name` hold.
const MAX_KEY_CHARS: usize = 140;

/// The key `typed` is limited by, or `None` for a name no directory could have: empty, longer
/// than the record holds, or with a control character.
pub(super) fn limit_key(typed: &str) -> Option<String> {
    let trimmed = typed.trim();
    let name = trimmed.split_once('\\').map_or(trimmed, |(_domain, name)| name.trim());
    let key = name.to_lowercase();
    let is_usable =
        (1..=MAX_KEY_CHARS).contains(&key.chars().count()) && !key.chars().any(char::is_control);
    is_usable.then_some(key)
}

/// Whether a sign-in asks the directory about `typed` at all, as far as this crate decides: any
/// other name is refused before that.
#[must_use]
pub fn is_directory_user_name(typed: &str) -> bool {
    limit_key(typed).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_name_typed_in_other_ways_is_one_key() {
        for typed in ["ana", " Ana ", "ACME\\ana", "acme\\ANA", "\\ana", "ACME\\ ana"] {
            assert_eq!(limit_key(typed).as_deref(), Some("ana"), "{typed:?}");
        }
        let upn = limit_key(" Ana@Example.com ");
        assert_eq!(upn.as_deref(), Some("ana@example.com"), "the same key as the email");
    }

    #[test]
    fn a_name_no_directory_could_have_has_no_key() {
        let long = "a".repeat(MAX_KEY_CHARS.saturating_add(1));
        for typed in ["", "  ", "ACME\\", "ana\nbob", "ana\0", &long] {
            assert_eq!(limit_key(typed), None, "{typed:?}");
        }
        assert!(limit_key(&"a".repeat(MAX_KEY_CHARS)).is_some());
    }
}
