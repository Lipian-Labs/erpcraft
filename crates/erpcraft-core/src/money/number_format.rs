// SPDX-License-Identifier: AGPL-3.0-only
//! How a locale writes a number: its decimal separator, its group separator and where groups
//! fall. The symbols are CLDR's for each locale listed in [`NumberFormat::for_locale`]; the full
//! CLDR set is not in ERPCraft yet. A tenant's locale (#73, `crate::tenant_settings::Locale`) takes
//! its format from here.

use super::write::MAX_SEPARATOR;

/// Where group separators fall in the integer part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    /// No group separators (`1234567.89`).
    None,
    /// Every three digits (`1,234,567.89`).
    Thousands,
    /// Three digits, then every two, as in India (`12,34,567.89`).
    Indian,
}

/// A locale's decimal separator, group separator and grouping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    decimal: &'static str,
    group: &'static str,
    grouping: Grouping,
}

/// Why a [`NumberFormat`] was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NumberFormatError {
    /// A separator is empty (a group separator may be empty only with [`Grouping::None`]), longer
    /// than four bytes, holds a digit, `-` or `+`, or both separators are the same.
    #[error(
        "the decimal and group separators must differ, be 1 to 4 bytes and hold no digit or sign"
    )]
    BadSeparators,
}

/// U+202F NARROW NO-BREAK SPACE, CLDR's group separator for French.
const NARROW_NO_BREAK_SPACE: &str = "\u{202F}";
/// U+00A0 NO-BREAK SPACE, CLDR's group separator for Canadian French.
const NO_BREAK_SPACE: &str = "\u{A0}";
/// The spaces a person may type where a locale's group separator is a space.
pub(crate) const SPACES: [&str; 3] = [" ", NO_BREAK_SPACE, NARROW_NO_BREAK_SPACE];

impl NumberFormat {
    /// Machine format: `.` and no groups (`-1234567.89`).
    pub const PLAIN: Self = Self { decimal: ".", group: "", grouping: Grouping::None };
    /// English and most of East Asia (`1,234,567.89`).
    pub const EN_US: Self = Self { decimal: ".", group: ",", grouping: Grouping::Thousands };
    /// German and most of continental Europe and Latin America (`1.234.567,89`).
    pub const DE_DE: Self = Self { decimal: ",", group: ".", grouping: Grouping::Thousands };
    /// French (`1 234 567,89`, with a narrow no-break space).
    pub const FR_FR: Self =
        Self { decimal: ",", group: NARROW_NO_BREAK_SPACE, grouping: Grouping::Thousands };
    /// Canadian French (`1 234 567,89`, with a no-break space).
    pub const FR_CA: Self =
        Self { decimal: ",", group: NO_BREAK_SPACE, grouping: Grouping::Thousands };
    /// Swiss German (`1’234’567.89`).
    pub const DE_CH: Self = Self { decimal: ".", group: "\u{2019}", grouping: Grouping::Thousands };
    /// India (`12,34,567.89`).
    pub const EN_IN: Self = Self { decimal: ".", group: ",", grouping: Grouping::Indian };

    /// Every built-in format, for tests and proofs.
    pub const ALL: [Self; 7] =
        [Self::PLAIN, Self::EN_US, Self::DE_DE, Self::FR_FR, Self::FR_CA, Self::DE_CH, Self::EN_IN];

    /// A format of one's own.
    ///
    /// # Errors
    /// [`NumberFormatError::BadSeparators`] if the separators could be confused with each other
    /// or with the digits and sign.
    pub fn new(
        decimal: &'static str,
        group: &'static str,
        grouping: Grouping,
    ) -> Result<Self, NumberFormatError> {
        let clean = |s: &str| {
            s.len() <= MAX_SEPARATOR
                && !s.bytes().any(|b| b.is_ascii_digit() || b == b'-' || b == b'+')
        };
        let group_ok =
            if grouping == Grouping::None { group.is_empty() } else { !group.is_empty() };
        let clean = clean(decimal) && clean(group);
        if decimal.is_empty() || !group_ok || !clean || Self::confusable(decimal, group) {
            return Err(NumberFormatError::BadSeparators);
        }
        Ok(Self { decimal, group, grouping })
    }

    /// Whether reading could take one separator for the other: one starts with the other, or
    /// the group separator is a space (so any of [`SPACES`] is read as one) and the decimal
    /// separator starts with a space too.
    fn confusable(decimal: &str, group: &str) -> bool {
        if group.is_empty() {
            return false;
        }
        let spaces_alike =
            SPACES.contains(&group) && SPACES.iter().any(|space| decimal.starts_with(space));
        decimal.starts_with(group) || group.starts_with(decimal) || spaces_alike
    }

    /// The format CLDR gives a BCP 47 locale tag (`en-US`, `de`, `fr-CA`), for the locales listed
    /// here; `None` for any other, since the full CLDR data is not in ERPCraft yet. Tenant
    /// settings (#73) validate the tag itself (`crate::tenant_settings::Locale`) and ask here for
    /// its format.
    ///
    /// Only the language and the region decide it: a script (`zh-Hant-TW`) or an extension
    /// (`es-MX-u-nu-latn`) changes neither.
    pub fn for_locale(tag: &str) -> Option<Self> {
        let tag = tag.to_ascii_lowercase().replace('_', "-");
        let mut subtags = tag.split('-');
        let language = subtags.next()?;
        match (language, Self::region(subtags)) {
            ("en", Some("in")) | ("hi", Some("in") | None) => Some(Self::EN_IN),
            ("de" | "it", Some("ch")) => Some(Self::DE_CH),
            ("es", Some("mx" | "us")) => Some(Self::EN_US),
            ("fr", Some("ca")) => Some(Self::FR_CA),
            ("pt", Some("br")) => Some(Self::DE_DE),
            ("en" | "ja" | "zh" | "ko" | "th" | "he", _) => Some(Self::EN_US),
            ("de" | "es" | "it" | "nl" | "id" | "tr" | "da" | "el", _) => Some(Self::DE_DE),
            ("fr", _) => Some(Self::FR_FR),
            _ => None,
        }
    }

    /// The region among the subtags after the language: two letters or three digits, after an
    /// optional script of four letters, and before any variant or extension.
    fn region<'a>(subtags: impl Iterator<Item = &'a str>) -> Option<&'a str> {
        subtags.take_while(|subtag| subtag.len() > 1).find(|subtag| subtag.len() != 4).filter(
            |subtag| {
                let letters = subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic());
                let digits = subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit());
                letters || digits
            },
        )
    }

    /// The decimal separator.
    pub const fn decimal(&self) -> &'static str {
        self.decimal
    }

    /// The group separator; empty with [`Grouping::None`].
    pub const fn group(&self) -> &'static str {
        self.group
    }

    /// Where group separators fall.
    pub const fn grouping(&self) -> Grouping {
        self.grouping
    }

    /// Whether the group separator is a space, so any of [`SPACES`] is read as one.
    pub(crate) fn group_is_space(&self) -> bool {
        SPACES.contains(&self.group)
    }
}

/// Whether a group separator goes before an integer digit that has `remaining` digits from it to
/// the end of the integer part, itself included (the first digit never has one before it).
pub(crate) fn is_boundary(grouping: Grouping, remaining: usize, first: bool) -> bool {
    const THOUSANDS: usize = 3;
    const INDIAN_LATER: usize = 2;
    if first {
        return false;
    }
    match grouping {
        Grouping::None => false,
        Grouping::Thousands => remaining.checked_rem(THOUSANDS) == Some(0),
        Grouping::Indian => {
            remaining == THOUSANDS
                || remaining
                    .checked_sub(THOUSANDS)
                    .is_some_and(|rest| rest > 0 && rest.checked_rem(INDIAN_LATER) == Some(0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_map_to_their_cldr_symbols() {
        assert_eq!(NumberFormat::for_locale("en-US"), Some(NumberFormat::EN_US));
        assert_eq!(NumberFormat::for_locale("de_AT"), Some(NumberFormat::DE_DE));
        assert_eq!(NumberFormat::for_locale("fr-CA"), Some(NumberFormat::FR_CA));
        assert_eq!(NumberFormat::for_locale("fr-BE"), Some(NumberFormat::FR_FR));
        assert_eq!(NumberFormat::for_locale("en-IN"), Some(NumberFormat::EN_IN));
        assert_eq!(NumberFormat::for_locale("xx"), None);
        assert_eq!(NumberFormat::for_locale("pt-BR"), Some(NumberFormat::DE_DE));
        assert_eq!(NumberFormat::for_locale("pt-PT"), None);
        assert_eq!(NumberFormat::for_locale("hi"), Some(NumberFormat::EN_IN));
    }

    #[test]
    fn a_script_or_an_extension_does_not_change_the_locales_format() {
        let same = [
            ("es-MX-u-nu-latn", "es-MX"),
            ("de-CH-u-co-phonebk", "de-CH"),
            ("zh-Hant-TW", "zh-TW"),
            ("fr-CA-x-private", "fr-CA"),
            ("en-u-nu-latn", "en"),
            ("es-419", "es"),
        ];
        for (long, short) in same {
            assert_eq!(NumberFormat::for_locale(long), NumberFormat::for_locale(short), "{long}");
            assert!(NumberFormat::for_locale(long).is_some(), "{long}");
        }
    }

    #[test]
    fn confusable_separators_are_refused() {
        for (decimal, group, grouping) in [
            (".", ".", Grouping::Thousands),
            ("", ",", Grouping::Thousands),
            (".", "", Grouping::Thousands),
            (".", ",", Grouping::None),
            ("1", ",", Grouping::Thousands),
            (".", "\u{2019}\u{2019}", Grouping::Thousands),
            (".", "-", Grouping::Thousands),
            // A group separator that is a space is read as any space, so none can be the decimal.
            (" ", "\u{202F}", Grouping::Thousands),
            ("\u{A0}.", " ", Grouping::Thousands),
            // One separator starting with the other.
            ("..", ".", Grouping::Thousands),
            (".", "..", Grouping::Thousands),
        ] {
            assert!(NumberFormat::new(decimal, group, grouping).is_err(), "{decimal:?} {group:?}");
        }
        assert!(NumberFormat::new(",", "'", Grouping::Thousands).is_ok());
        assert!(NumberFormat::new(" ", ",", Grouping::Thousands).is_ok());
        for format in NumberFormat::ALL {
            let rebuilt = NumberFormat::new(format.decimal, format.group, format.grouping);
            assert_eq!(rebuilt, Ok(format));
        }
    }

    #[test]
    fn indian_groups_are_three_then_two() {
        let at = |k: usize| -> Vec<usize> {
            (0..k).filter(|&j| is_boundary(Grouping::Indian, k - j, j == 0)).collect()
        };
        // 1,23,45,678: separators before digits 1, 3 and 5 of 8.
        assert_eq!(at(8), [1, 3, 5]);
        assert_eq!(at(3), Vec::<usize>::new());
        assert_eq!(at(4), [1]);
    }
}
