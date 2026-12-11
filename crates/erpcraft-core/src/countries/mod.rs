// SPDX-License-Identifier: AGPL-3.0-only
//! Countries (ISO 3166-1): the officially assigned alpha-2 codes and English short names that
//! every tenant's `country` rows are filled from (#74), and the lookup by code that
//! [`crate::tenant_settings::CountryCode`] checks against.

mod iso_3166;

pub use iso_3166::COUNTRIES;

/// ISO 3166-1 alpha-2 codes are two letters.
pub const ALPHA_2_LENGTH: u16 = 2;

/// One ISO 3166-1 country.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Country {
    /// The alpha-2 code, two capital letters (`"US"`).
    pub alpha_2: &'static str,
    /// The English short name, as ISO writes it (`"United States of America (the)"`).
    pub name: &'static str,
}

impl Country {
    /// A row of the table.
    const fn new(alpha_2: &'static str, name: &'static str) -> Self {
        Self { alpha_2, name }
    }
}

/// The country whose alpha-2 code is exactly `alpha_2` (two capital letters), if ISO 3166-1
/// assigns it.
pub fn by_alpha_2(alpha_2: &str) -> Option<&'static Country> {
    COUNTRIES
        .binary_search_by(|country| country.alpha_2.cmp(alpha_2))
        .ok()
        .and_then(|index| COUNTRIES.get(index))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// How many alpha-2 codes ISO 3166-1 officially assigns.
    const ISO_3166_ASSIGNED: usize = 249;

    #[test]
    fn should_hold_every_officially_assigned_code() {
        assert_eq!(COUNTRIES.len(), ISO_3166_ASSIGNED);
    }

    #[test]
    fn should_be_sorted_by_code_with_no_duplicates() {
        for pair in COUNTRIES.windows(2) {
            if let [before, after] = pair {
                assert!(before.alpha_2 < after.alpha_2, "{before:?} then {after:?}");
            }
        }
    }

    #[test]
    fn should_have_two_capital_letters_in_every_code() {
        for country in COUNTRIES {
            let length = usize::from(ALPHA_2_LENGTH);
            let letters = country.alpha_2.bytes().all(|byte| byte.is_ascii_uppercase());
            assert!(country.alpha_2.len() == length && letters, "{country:?}");
        }
    }

    /// Each name is also a record's name, which is unique within its tenant.
    #[test]
    fn should_give_every_country_its_own_trimmed_name() {
        let mut names = HashSet::new();
        for country in COUNTRIES {
            let trimmed = country.name.trim() == country.name;
            assert!(!country.name.is_empty() && trimmed, "{country:?}");
            assert!(names.insert(country.name), "{country:?} repeats a name");
        }
    }

    #[test]
    fn should_find_assigned_codes_and_nothing_else() {
        let us = by_alpha_2("US").map(|country| country.name);
        assert_eq!(us, Some("United States of America (the)"));
        for code in ["AD", "DE", "ZW"] {
            assert_eq!(by_alpha_2(code).map(|country| country.alpha_2), Some(code));
        }
        // XK is user-assigned (Kosovo), UK exceptionally reserved, XX and AA never assigned.
        for code in ["XK", "UK", "XX", "AA", "us", "", "USA"] {
            assert_eq!(by_alpha_2(code), None, "{code:?}");
        }
    }
}
