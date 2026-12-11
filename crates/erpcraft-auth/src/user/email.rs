// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/user/user.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! An email address as ERPCraft stores it: trimmed and lower-cased, as Frappe's `User.autoname`
//! and `validate` store it (`email.strip().lower()`), so `Ana@Example.com ` and
//! `ana@example.com` are one user and sign in alike.
//!
//! The shape checked is the one the database checks (`user_email_shape` in
//! `20261213100000_users_and_sign_in.sql`): one `@` with something on each side, and no white
//! space. Frappe's fuller address check is left to the mail module; whether an address can take
//! mail is proven by sending it some.

use erpcraft_meta::DEFAULT_DATA_LENGTH;

use super::field_error::UserFieldError;

/// A normalised email address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Email(String);

impl Email {
    /// `typed`, trimmed and lower-cased, if it is shaped like an address and fits the field.
    ///
    /// # Errors
    /// [`UserFieldError::Email`] otherwise.
    pub fn parse(typed: &str) -> Result<Self, UserFieldError> {
        let normalised = typed.trim().to_lowercase();
        if normalised.chars().count() > usize::from(DEFAULT_DATA_LENGTH) {
            return Err(UserFieldError::Email);
        }
        match normalised.split_once('@') {
            Some((local, domain)) if is_address_part(local) && is_address_part(domain) => {
                Ok(Self(normalised))
            }
            _ => Err(UserFieldError::Email),
        }
    }

    /// The address.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `true` for a non-empty part of an address with no `@`, white space or control character.
fn is_address_part(part: &str) -> bool {
    !part.is_empty() && !part.chars().any(|c| c == '@' || c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_is_trimmed_and_lower_cased() {
        let email = Email::parse("  Ana.Lopez@Example.COM ").unwrap();
        assert_eq!(email.as_str(), "ana.lopez@example.com");
    }

    #[test]
    fn things_that_are_not_addresses_are_refused() {
        let long = format!("{}@example.com", "a".repeat(usize::from(DEFAULT_DATA_LENGTH)));
        for typed in [
            "",
            "   ",
            "ana",
            "@example.com",
            "ana@",
            "a@b@c",
            "ana lopez@example.com",
            "ana@exa\tmple.com",
            &long,
        ] {
            assert_eq!(Email::parse(typed), Err(UserFieldError::Email), "{typed:?}");
        }
    }
}
