// SPDX-License-Identifier: AGPL-3.0-only
//! A new user's details, checked before they reach the database.
//!
//! Language and time zone are checked by shape only, as text: a BCP 47 language tag (`en`,
//! `en-US`, `pt-BR`) and an IANA time zone name (`UTC`, `America/Chicago`). Tenant settings
//! (#92) bring `Locale` and `TimeZone` types that know the real lists; these checks should give
//! way to them once that is in. Empty means "the tenant's setting", as in Frappe.

use std::ops::RangeInclusive;

use erpcraft_meta::DEFAULT_DATA_LENGTH;

use super::email::Email;
use super::field_error::UserFieldError;

/// Longest language tag taken (BCP 47's practical limit, RFC 5646 section 4.4.1).
const LANGUAGE_TAG_MAX_LENGTH: usize = 35;

/// Letters in a language tag's first part (ISO 639-1 or 639-2/3).
const PRIMARY_LANGUAGE_LENGTHS: RangeInclusive<usize> = 2..=3;

/// Letters or digits in each later part of a language tag.
const LANGUAGE_SUBTAG_LENGTHS: RangeInclusive<usize> = 1..=8;

/// Longest time zone name taken; IANA names are far shorter.
const TIME_ZONE_MAX_LENGTH: usize = 64;

/// Staff work in the desktop app; portal users (customers, suppliers) come with Phase 10.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UserType {
    /// Frappe's "System User", and a new user's default.
    #[default]
    Staff,
    /// Frappe's "Website User".
    Portal,
}

impl UserType {
    /// The value stored in `"user".user_type`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Staff => "Staff",
            Self::Portal => "Portal",
        }
    }
}

/// A new user's details as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewUser<'input> {
    /// The email, also the user's name; trimmed and lower-cased when stored.
    pub email: &'input str,
    /// The name people see; trimmed when stored.
    pub full_name: &'input str,
    /// A language tag, or `None` for the tenant's language.
    pub language: Option<&'input str>,
    /// An IANA time zone name, or `None` for the tenant's time zone.
    pub time_zone: Option<&'input str>,
    /// Staff or portal.
    pub user_type: UserType,
}

/// A new user's details after every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedUser {
    pub(crate) email: Email,
    pub(crate) full_name: String,
    pub(crate) language: Option<String>,
    pub(crate) time_zone: Option<String>,
    pub(crate) user_type: UserType,
}

impl NewUser<'_> {
    /// The details normalised, if every field is acceptable.
    ///
    /// # Errors
    /// The first field refused.
    pub(crate) fn check(&self) -> Result<CheckedUser, UserFieldError> {
        let email = Email::parse(self.email)?;
        let full_name = self.full_name.trim();
        if full_name.is_empty() || full_name.chars().count() > usize::from(DEFAULT_DATA_LENGTH) {
            return Err(UserFieldError::FullName);
        }
        let language = checked(self.language, is_language_tag, UserFieldError::Language)?;
        let time_zone = checked(self.time_zone, is_time_zone_name, UserFieldError::TimeZone)?;
        Ok(CheckedUser {
            email,
            full_name: full_name.to_owned(),
            language,
            time_zone,
            user_type: self.user_type,
        })
    }
}

/// `value` owned if `is_valid` takes it, `None` if absent, `error` if refused.
fn checked(
    value: Option<&str>,
    is_valid: fn(&str) -> bool,
    error: UserFieldError,
) -> Result<Option<String>, UserFieldError> {
    match value {
        None => Ok(None),
        Some(value) if is_valid(value) => Ok(Some(value.to_owned())),
        Some(_) => Err(error),
    }
}

/// `true` for a BCP 47 shaped tag: two or three lower-case letters, then any number of `-` and
/// one to eight letters or digits.
fn is_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let primary_ok = parts.next().is_some_and(|primary| {
        PRIMARY_LANGUAGE_LENGTHS.contains(&primary.len())
            && primary.bytes().all(|byte| byte.is_ascii_lowercase())
    });
    tag.len() <= LANGUAGE_TAG_MAX_LENGTH
        && primary_ok
        && parts.all(|part| {
            LANGUAGE_SUBTAG_LENGTHS.contains(&part.len())
                && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

/// `true` for an IANA shaped name: parts separated by `/`, each of ASCII letters, digits, `_`,
/// `+` and `-`, starting with a letter.
fn is_time_zone_name(name: &str) -> bool {
    let starts_with_letter = name.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic());
    name.len() <= TIME_ZONE_MAX_LENGTH
        && starts_with_letter
        && name.split('/').all(|part| {
            !part.is_empty()
                && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_user<'a>(language: Option<&'a str>, time_zone: Option<&'a str>) -> NewUser<'a> {
        NewUser {
            email: "Ana@Example.com",
            full_name: "  Ana Lopez ",
            language,
            time_zone,
            user_type: UserType::default(),
        }
    }

    #[test]
    fn details_are_normalised() {
        let checked = new_user(Some("en-US"), Some("America/Chicago")).check().unwrap();
        assert_eq!(checked.email.as_str(), "ana@example.com");
        assert_eq!(checked.full_name, "Ana Lopez");
        assert_eq!(checked.language.as_deref(), Some("en-US"));
        assert_eq!(checked.time_zone.as_deref(), Some("America/Chicago"));
        assert_eq!(checked.user_type, UserType::Staff);
    }

    #[test]
    fn language_and_time_zone_may_be_left_to_the_tenant() {
        let checked = new_user(None, None).check().unwrap();
        assert_eq!((checked.language, checked.time_zone), (None, None));
    }

    #[test]
    fn language_tags_are_checked_by_shape() {
        for good in ["en", "fil", "pt-BR", "zh-Hant-TW", "es-419"] {
            assert!(is_language_tag(good), "{good}");
        }
        for bad in ["", "e", "EN", "english", "en_US", "en-", "en-toolongsub", "en US"] {
            assert!(!is_language_tag(bad), "{bad}");
        }
    }

    #[test]
    fn time_zones_are_checked_by_shape() {
        for good in ["UTC", "America/Chicago", "America/Argentina/Buenos_Aires", "Etc/GMT+5"] {
            assert!(is_time_zone_name(good), "{good}");
        }
        for bad in ["", "/UTC", "America/", "America//Chicago", "1UTC", "Europe/Paris ", "../etc"] {
            assert!(!is_time_zone_name(bad), "{bad}");
        }
    }

    #[test]
    fn each_refused_field_is_named() {
        assert_eq!(new_user(Some("english"), None).check(), Err(UserFieldError::Language));
        assert_eq!(new_user(None, Some("Mars/Base")).check().map(|_| ()), Ok(()));
        assert_eq!(new_user(None, Some("Mars Base")).check(), Err(UserFieldError::TimeZone));
        let nameless = NewUser { full_name: "   ", ..new_user(None, None) };
        assert_eq!(nameless.check(), Err(UserFieldError::FullName));
        let no_email = NewUser { email: "ana", ..new_user(None, None) };
        assert_eq!(no_email.check(), Err(UserFieldError::Email));
    }

    #[test]
    fn user_types_match_the_record_type() {
        let user = erpcraft_core::user();
        let field = user.field("user_type").unwrap();
        let erpcraft_meta::FieldKind::Select { options } = &field.kind else {
            panic!("user_type is a select");
        };
        let stored: Vec<&str> = [UserType::Staff, UserType::Portal].map(UserType::as_str).to_vec();
        assert_eq!(options, &stored);
    }
}
