// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/setup/doctype/company/company.py),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-11.
//! A company's default abbreviation, from `Company.validate_abbr` in ERPNext's `company.py`.
//!
//! ERPNext fills an empty abbreviation with the first character of every word of the company
//! name, upper-cased (`"".join(c[0] for c in self.company_name.split()).upper()`), then strips
//! the result and refuses an empty one. The server applies it when a company is created or
//! saved without an abbreviation; the refusal of an empty one is the record type's `required`
//! flag, and the database's `company_abbr_trimmed` check refuses white space around it.
//!
//! Words are split on Unicode white space ([`str::split_whitespace`]). Python's `str.split()`
//! also splits on the four ASCII separators `\x1c` to `\x1f`; they are control characters, which
//! a company name may not hold, so the difference never reaches a stored name. Upper-casing is
//! Unicode's full mapping in both (`ß` becomes `SS`).

/// The abbreviation ERPNext gives a company named `company_name`: the first character of each
/// word, upper-cased. Empty when the name has no words.
pub fn default_company_abbr(company_name: &str) -> String {
    company_name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_first_letter_of_each_word_upper_cased() {
        // Worked by hand: "Lipian" gives L, "labs" gives l, upper-cased L.
        assert_eq!(default_company_abbr("Lipian labs"), "LL");
        assert_eq!(default_company_abbr("acme tools and dies ltd"), "ATADL");
    }

    #[test]
    fn any_run_of_white_space_separates_words() {
        assert_eq!(default_company_abbr("  North\tSea \n Steel  "), "NSS");
    }

    #[test]
    fn keeps_digits_and_symbols_as_they_are() {
        assert_eq!(default_company_abbr("3M & co"), "3&C");
    }

    #[test]
    fn upper_cases_with_the_full_unicode_mapping() {
        // `ß` upper-cases to two letters, as Python's `str.upper` does; `é` to `É`.
        assert_eq!(default_company_abbr("ßeta éclair"), "SSÉ");
    }

    #[test]
    fn a_name_without_words_gives_nothing() {
        assert_eq!(default_company_abbr(""), "");
        assert_eq!(default_company_abbr(" \t "), "");
    }
}
