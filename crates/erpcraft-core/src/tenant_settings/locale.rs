// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's locale: a BCP 47 language tag (RFC 5646) of a language, an optional script and an
//! optional region (`en-US`, `de`, `zh-Hant-TW`, `es-419`).
//!
//! The tag decides how numbers are written ([`Locale::number_format`]). It is read in any case and
//! with `_` or `-` between its parts, and kept in BCP 47's canonical form: the language in lower
//! case, the script in title case, the region in upper case. Extended language subtags, variants,
//! extensions and private use are refused for now, each with its own reason; nothing reads them
//! yet. Whether the language or region is one the registry assigns is not checked: a tag of the
//! right shape is accepted, and [`Locale::number_format`] says whether ERPCraft knows its format.

use std::fmt;
use std::ops::RangeInclusive;
use std::str::FromStr;

use crate::money::NumberFormat;

/// Longest text read as a tag. RFC 5646 (section 4.4.1) asks for room for 35 characters; a tag
/// ERPCraft accepts is at most 12 (`zh-Hant-TW`, `yue-Hant-419`).
pub const MAX_LOCALE_LENGTH: u16 = 35;

/// A language subtag: two or three letters (ISO 639).
const LANGUAGE_LENGTHS: RangeInclusive<usize> = 2..=3;
/// A script subtag: four letters (ISO 15924).
const SCRIPT_LENGTH: usize = 4;
/// A region subtag of letters (ISO 3166-1 alpha-2).
const REGION_LETTERS: usize = 2;
/// A region subtag of digits (UN M.49, such as `419` for Latin America).
const REGION_DIGITS: usize = 3;
/// An extended language subtag after the language: three letters.
const EXTLANG_LENGTH: usize = 3;
/// A variant of letters and digits.
const VARIANT_LENGTHS: RangeInclusive<usize> = 5..=8;
/// A variant of four characters starting with a digit (`1901`).
const DIGIT_VARIANT_LENGTH: usize = 4;
/// The singleton that starts a private-use part.
const PRIVATE_USE: &str = "x";

/// A BCP 47 tag of a language, an optional script and an optional region, in canonical form.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Locale {
    tag: String,
    language: String,
    script: Option<String>,
    region: Option<String>,
}

/// The parts of a BCP 47 tag that ERPCraft does not accept yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalePart {
    /// Three letters after the language (`zh-yue`).
    ExtendedLanguage,
    /// A variant (`de-DE-1901`, `sl-rozaj`).
    Variant,
    /// An extension, starting with a single letter or digit (`en-US-u-nu-latn`).
    Extension,
    /// Private use, starting with `x` (`en-x-custom`).
    PrivateUse,
}

impl LocalePart {
    /// What the part is called, with its article.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExtendedLanguage => "an extended language subtag",
            Self::Variant => "a variant",
            Self::Extension => "an extension",
            Self::PrivateUse => "a private-use part",
        }
    }
}

impl fmt::Display for LocalePart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a locale tag was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LocaleError {
    /// Nothing was given.
    #[error("the locale is empty: use a BCP 47 tag such as en-US")]
    Empty,
    /// The text is longer than any tag ERPCraft reads; it was not looked at.
    #[error("the locale is {length} bytes long, more than the {limit} a BCP 47 tag may have here")]
    TooLong {
        /// Its length in bytes.
        length: usize,
        /// [`MAX_LOCALE_LENGTH`].
        limit: usize,
    },
    /// The tag does not start with a language of two or three letters.
    #[error("locale {tag:?} must start with a language of 2 or 3 letters, not {subtag:?}")]
    Language {
        /// The tag as given.
        tag: String,
        /// Its first part.
        subtag: String,
    },
    /// The tag has a part of BCP 47 that ERPCraft does not accept yet.
    #[error(
        "locale {tag:?} has {part} ({subtag:?}), which is not accepted yet: use a language, an \
         optional script and an optional region only"
    )]
    Unsupported {
        /// The tag as given.
        tag: String,
        /// The first part not accepted.
        subtag: String,
        /// What kind of part it is.
        part: LocalePart,
    },
    /// A part is neither a script (4 letters) nor a region (2 letters or 3 digits) where one may
    /// stand, nor any other part of BCP 47.
    #[error(
        "locale {tag:?} has {subtag:?} where a script (4 letters) or a region (2 letters or 3 \
         digits) may stand"
    )]
    Malformed {
        /// The tag as given.
        tag: String,
        /// The part that does not fit.
        subtag: String,
    },
}

impl Locale {
    /// The tag in canonical form (`en-US`, `zh-Hant-TW`).
    pub fn as_str(&self) -> &str {
        &self.tag
    }

    /// The language, in lower case (`en`).
    pub fn language(&self) -> &str {
        &self.language
    }

    /// The script, in title case (`Hant`), if the tag has one.
    pub fn script(&self) -> Option<&str> {
        self.script.as_deref()
    }

    /// The region, in upper case (`US`) or as three digits (`419`), if the tag has one.
    pub fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }

    /// How this locale writes numbers, through [`NumberFormat::for_locale`]: `None` for a locale
    /// whose format ERPCraft does not know yet.
    pub fn number_format(&self) -> Option<NumberFormat> {
        NumberFormat::for_locale(&self.tag)
    }

    /// A locale of parts already checked and in canonical case.
    fn from_parts(language: String, script: Option<String>, region: Option<String>) -> Self {
        let tag = [Some(language.as_str()), script.as_deref(), region.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("-");
        Self { tag, language, script, region }
    }
}

impl Default for Locale {
    /// `en-US`, ERPCraft's default until a tenant chooses its own.
    fn default() -> Self {
        Self::from_parts("en".to_owned(), None, Some("US".to_owned()))
    }
}

impl FromStr for Locale {
    type Err = LocaleError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.is_empty() {
            return Err(LocaleError::Empty);
        }
        let limit = usize::from(MAX_LOCALE_LENGTH);
        if value.len() > limit {
            return Err(LocaleError::TooLong { length: value.len(), limit });
        }
        let normalised = value.replace('_', "-");
        let mut subtags = normalised.split('-');
        let language = subtags.next().unwrap_or_default();
        if !is_language(language) {
            return Err(language_refusal(value, language));
        }
        let mut next = subtags.next();
        let script = next.filter(|subtag| is_script(subtag)).map(title_case);
        if script.is_some() {
            next = subtags.next();
        }
        let region = next.filter(|subtag| is_region(subtag)).map(str::to_ascii_uppercase);
        if region.is_some() {
            next = subtags.next();
        }
        if let Some(subtag) = next {
            let after_language = script.is_none() && region.is_none();
            return Err(subtag_refusal(value, subtag, after_language));
        }
        Ok(Self::from_parts(language.to_ascii_lowercase(), script, region))
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.tag)
    }
}

fn is_letters(subtag: &str) -> bool {
    subtag.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_language(subtag: &str) -> bool {
    LANGUAGE_LENGTHS.contains(&subtag.len()) && is_letters(subtag)
}

fn is_script(subtag: &str) -> bool {
    subtag.len() == SCRIPT_LENGTH && is_letters(subtag)
}

fn is_region(subtag: &str) -> bool {
    let letters = subtag.len() == REGION_LETTERS && is_letters(subtag);
    let digits = subtag.len() == REGION_DIGITS && subtag.bytes().all(|b| b.is_ascii_digit());
    letters || digits
}

/// `hant` as `Hant`.
fn title_case(subtag: &str) -> String {
    let lower = subtag.to_ascii_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Why a first part that is not a language was refused: private use (`x-...`) has its own reason.
fn language_refusal(tag: &str, subtag: &str) -> LocaleError {
    if subtag.eq_ignore_ascii_case(PRIVATE_USE) {
        return unsupported(tag, subtag, LocalePart::PrivateUse);
    }
    LocaleError::Language { tag: tag.to_owned(), subtag: subtag.to_owned() }
}

/// Why `subtag`, the first part after the language, script and region, was refused.
/// `after_language` is set when it follows the language directly.
fn subtag_refusal(tag: &str, subtag: &str, after_language: bool) -> LocaleError {
    let alphanumeric = !subtag.is_empty() && subtag.bytes().all(|b| b.is_ascii_alphanumeric());
    let starts_with_digit = subtag.bytes().next().is_some_and(|b| b.is_ascii_digit());
    let length = subtag.len();
    let part = if !alphanumeric {
        None
    } else if subtag.eq_ignore_ascii_case(PRIVATE_USE) {
        Some(LocalePart::PrivateUse)
    } else if length == 1 {
        Some(LocalePart::Extension)
    } else if after_language && length == EXTLANG_LENGTH && is_letters(subtag) {
        Some(LocalePart::ExtendedLanguage)
    } else if VARIANT_LENGTHS.contains(&length)
        || (length == DIGIT_VARIANT_LENGTH && starts_with_digit)
    {
        Some(LocalePart::Variant)
    } else {
        None
    };
    match part {
        Some(part) => unsupported(tag, subtag, part),
        None => LocaleError::Malformed { tag: tag.to_owned(), subtag: subtag.to_owned() },
    }
}

fn unsupported(tag: &str, subtag: &str, part: LocalePart) -> LocaleError {
    LocaleError::Unsupported { tag: tag.to_owned(), subtag: subtag.to_owned(), part }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(tag: &str) -> Result<Locale, LocaleError> {
        tag.parse()
    }

    fn refused_part(tag: &str) -> Option<LocalePart> {
        match parse(tag) {
            Err(LocaleError::Unsupported { part, .. }) => Some(part),
            _ => None,
        }
    }

    #[test]
    fn should_default_to_en_us() {
        let locale = Locale::default();
        assert_eq!(locale.as_str(), "en-US");
        assert_eq!(parse("en-US"), Ok(locale));
    }

    #[test]
    fn should_keep_the_canonical_form_whatever_the_case_and_separator() {
        for (given, canonical) in [
            ("en-US", "en-US"),
            ("en_us", "en-US"),
            ("EN-us", "en-US"),
            ("de", "de"),
            ("zh-hant-tw", "zh-Hant-TW"),
            ("ZH_HANT", "zh-Hant"),
            ("es-419", "es-419"),
            ("yue-Hant-HK", "yue-Hant-HK"),
        ] {
            assert_eq!(parse(given).map(|locale| locale.to_string()), Ok(canonical.to_owned()));
        }
    }

    #[test]
    fn should_give_each_part_on_its_own() {
        let locale = parse("zh_hant_tw").unwrap();
        let parts = (locale.language(), locale.script(), locale.region());
        assert_eq!(parts, ("zh", Some("Hant"), Some("TW")));
        let plain = parse("fr").unwrap();
        assert_eq!((plain.script(), plain.region()), (None, None));
    }

    #[test]
    fn should_refuse_a_missing_or_overlong_tag() {
        assert_eq!(parse(""), Err(LocaleError::Empty));
        let limit = usize::from(MAX_LOCALE_LENGTH);
        let long = "a".repeat(limit + 1);
        assert_eq!(parse(&long), Err(LocaleError::TooLong { length: limit + 1, limit }));
    }

    #[test]
    fn should_refuse_a_tag_that_does_not_start_with_a_language() {
        for (tag, subtag) in [("e", "e"), ("engl-US", "engl"), ("12-US", "12"), ("-US", "")] {
            assert_eq!(
                parse(tag),
                Err(LocaleError::Language { tag: tag.to_owned(), subtag: subtag.to_owned() }),
                "{tag}"
            );
        }
    }

    #[test]
    fn should_say_which_part_is_not_accepted_yet() {
        assert_eq!(refused_part("zh-yue"), Some(LocalePart::ExtendedLanguage));
        assert_eq!(refused_part("de-DE-1901"), Some(LocalePart::Variant));
        assert_eq!(refused_part("sl-rozaj"), Some(LocalePart::Variant));
        assert_eq!(refused_part("en-US-u-nu-latn"), Some(LocalePart::Extension));
        assert_eq!(refused_part("fr-CA-x-private"), Some(LocalePart::PrivateUse));
        assert_eq!(refused_part("x-whatever"), Some(LocalePart::PrivateUse));
    }

    #[test]
    fn should_refuse_a_part_out_of_place() {
        for (tag, subtag) in [("en-US-US", "US"), ("en-", ""), ("en--US", ""), ("en-U$", "U$")] {
            assert_eq!(
                parse(tag),
                Err(LocaleError::Malformed { tag: tag.to_owned(), subtag: subtag.to_owned() }),
                "{tag}"
            );
        }
    }

    #[test]
    fn should_take_the_number_format_from_the_tag() {
        assert_eq!(parse("en_us").unwrap().number_format(), Some(NumberFormat::EN_US));
        assert_eq!(parse("fr-CA").unwrap().number_format(), Some(NumberFormat::FR_CA));
        assert_eq!(parse("zh-Hant-TW").unwrap().number_format(), Some(NumberFormat::EN_US));
        assert_eq!(parse("pt-PT").unwrap().number_format(), None);
    }
}
