// SPDX-License-Identifier: AGPL-3.0-only
//! A country as a person or a request names it: an ISO 3166-1 alpha-2 code (`US`, `DE`) that
//! ISO assigns, checked against [`crate::countries::COUNTRIES`].
//!
//! The code is what is typed and how a country is looked up; it is not what is stored. Company's
//! and the tenant settings' `country` hold the id of the tenant's own `country` row with that code
//! (#74), which the server finds by `tenant_id` and `code`, and the database refuses an id that is
//! not one of the tenant's countries.

use std::fmt;
use std::str::FromStr;

use crate::countries::{ALPHA_2_LENGTH, Country, by_alpha_2};

/// An ISO 3166-1 alpha-2 code that ISO assigns, in upper case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CountryCode(&'static Country);

/// Why a country code was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CountryError {
    /// The code is not two ASCII letters.
    #[error("{value:?} is not an ISO 3166-1 alpha-2 country code: use two letters, such as US")]
    Malformed {
        /// The code as given.
        value: String,
    },
    /// The code has the right shape, but ISO 3166-1 gives it to no country (`XX`, or `XK`, which
    /// is user-assigned).
    #[error("{value:?} is not the ISO 3166-1 alpha-2 code of any country")]
    Unassigned {
        /// The code as given.
        value: String,
    },
}

impl CountryCode {
    /// The code, in upper case.
    pub fn as_str(&self) -> &'static str {
        self.0.alpha_2
    }

    /// The country with this code, and its English short name.
    pub fn country(&self) -> &'static Country {
        self.0
    }
}

impl FromStr for CountryCode {
    type Err = CountryError;

    /// Reads two ASCII letters in any case, nothing around them, that ISO assigns to a country.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let letters = value.bytes().all(|b| b.is_ascii_alphabetic());
        if value.len() != usize::from(ALPHA_2_LENGTH) || !letters {
            return Err(CountryError::Malformed { value: value.to_owned() });
        }
        by_alpha_2(&value.to_ascii_uppercase())
            .map(Self)
            .ok_or_else(|| CountryError::Unassigned { value: value.to_owned() })
    }
}

impl fmt::Display for CountryCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_accept_two_letters_in_any_case_and_keep_upper_case() {
        for (given, kept) in [("US", "US"), ("de", "DE"), ("Fr", "FR")] {
            let code = given.parse::<CountryCode>().unwrap();
            assert_eq!(code.as_str(), kept);
        }
    }

    #[test]
    fn should_refuse_anything_but_two_ascii_letters() {
        for value in ["", "U", "USA", "U1", "12", " US", "US ", "ÜS", "U-"] {
            assert_eq!(
                value.parse::<CountryCode>(),
                Err(CountryError::Malformed { value: value.to_owned() }),
                "{value:?}"
            );
        }
    }

    #[test]
    fn should_refuse_codes_iso_gives_no_country() {
        for value in ["XX", "xk", "UK", "AA", "ZZ"] {
            assert_eq!(
                value.parse::<CountryCode>(),
                Err(CountryError::Unassigned { value: value.to_owned() }),
                "{value:?}"
            );
        }
    }

    #[test]
    fn should_name_the_country_it_stands_for() {
        let code = "de".parse::<CountryCode>().unwrap();
        assert_eq!((code.country().alpha_2, code.country().name), ("DE", "Germany"));
    }
}
