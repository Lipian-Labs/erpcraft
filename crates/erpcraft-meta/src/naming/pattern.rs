// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/hooks.py: naming_series_variables,
// erpnext/accounts/utils.py: parse_naming_series_variable),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Ported from the Frappe framework (frappe/model/naming.py: NamingSeries, parse_naming_series),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! A numbering series pattern, parsed: `SINV-.YYYY.-.#####` as typed parts.
//!
//! As in Frappe, the pattern is split at `.` and empty parts are skipped. Each part is:
//!
//! - a run of `#`: where the number goes, with at least that many digits (exactly one such part);
//! - a date token: `YYYY`, `YY`, `MM`, `DD`, `JJJ` (day of the year) or `WW` (the week, see
//!   [`SeriesDate::consecutive_week`]);
//! - `ABBR`: the company's abbreviation (ERPNext's naming variable of that name);
//! - `{field}`: the value of one of the record's fields;
//! - anything else is literal text, of `A-Z`, `0-9` and `-`.
//!
//! What differs from Frappe, and why:
//!
//! - A pattern without a `#` run is refused; Frappe quietly appends `.#####`. A record type's
//!   definition should say what its names look like.
//! - A field token needs braces. Frappe also reads a bare part that happens to match a field
//!   name as that field, so adding a field could change what an old pattern writes.
//! - ERPNext's `FY` and `TFY` (the fiscal year) are refused until fiscal years exist (phase 2),
//!   and so are Frappe's `timestamp` (a time of day, with spaces and `:`) and the custom
//!   variables apps may hook in.
//! - Literal text is limited to `A-Z`, `0-9` and `-`, which ERPCraft's definitions already
//!   required: a name appears in URLs (`/api/v1/<plural>/{name}`), where `/` and spaces get in
//!   the way.

use super::counter::MAX_DIGITS;
use super::date::SeriesDate;
use super::error::PatternError;
use crate::definition::DEFAULT_DATA_LENGTH;
use crate::ident::is_safe_name;

/// The most characters a record name has: the name column's length.
pub const MAX_NAME_LENGTH: usize = DEFAULT_DATA_LENGTH as usize;

/// The most bytes a pattern's text may have.
pub const MAX_PATTERN_LENGTH: usize = DEFAULT_DATA_LENGTH as usize;

/// The most characters a company abbreviation may have, as a data field's length: Company's
/// `abbr` field is defined with it (`erpcraft-core`), so every abbreviation a company can be
/// saved with fits [`MAX_ABBR_LENGTH`]. ERPNext's abbreviations are a company's initials; ten
/// leaves room.
pub const ABBR_FIELD_LENGTH: u16 = 10;

/// The most characters a company abbreviation may put into a name. A definition is checked as
/// if the abbreviation were this long, and writing a name refuses a longer one, so the check
/// holds. The same number as [`ABBR_FIELD_LENGTH`], the length Company's `abbr` field has.
pub const MAX_ABBR_LENGTH: usize = ABBR_FIELD_LENGTH as usize;

/// The most characters an int field's value has as text: `-9223372036854775808`.
pub const INT_TEXT_LENGTH: usize = 20;

/// The characters a date field's value has as text: ISO 8601, `2026-12-10`.
pub const DATE_TEXT_LENGTH: usize = 10;

/// What separates the parts of a pattern.
const PART_SEPARATOR: char = '.';
/// The character a run of which marks the number.
const COUNTER_MARK: u8 = b'#';
/// ERPNext's token for the company abbreviation.
const ABBR_TOKEN: &str = "ABBR";
/// Tokens ERPNext or Frappe fill that ERPCraft cannot yet.
const UNSUPPORTED_TOKENS: [&str; 3] = ["FY", "TFY", "timestamp"];
/// The years `YY` keeps: the last two digits.
const CENTURY: u16 = 100;

/// A date token, filled from the date the name is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateToken {
    /// `YYYY`: the year, four digits.
    Year,
    /// `YY`: the year's last two digits.
    ShortYear,
    /// `MM`: the month, two digits.
    Month,
    /// `DD`: the day of the month, two digits.
    Day,
    /// `JJJ`: the day of the year, three digits.
    DayOfYear,
    /// `WW`: the week, two digits ([`SeriesDate::consecutive_week`]).
    Week,
}

impl DateToken {
    const ALL: [Self; 6] =
        [Self::Year, Self::ShortYear, Self::Month, Self::Day, Self::DayOfYear, Self::Week];

    /// The token as a pattern writes it.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Year => "YYYY",
            Self::ShortYear => "YY",
            Self::Month => "MM",
            Self::Day => "DD",
            Self::DayOfYear => "JJJ",
            Self::Week => "WW",
        }
    }

    /// How many digits it writes, always: the value is padded with zeros.
    pub const fn width(self) -> u8 {
        match self {
            Self::Year => 4,
            Self::DayOfYear => 3,
            Self::ShortYear | Self::Month | Self::Day | Self::Week => 2,
        }
    }

    /// Its value on `date`.
    pub fn value(self, date: SeriesDate) -> u32 {
        match self {
            Self::Year => u32::from(date.year()),
            Self::ShortYear => u32::from(date.year() % CENTURY),
            Self::Month => u32::from(date.month()),
            Self::Day => u32::from(date.day()),
            Self::DayOfYear => u32::from(date.day_of_year()),
            Self::Week => date.consecutive_week(),
        }
    }

    fn from_part(part: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.token() == part)
    }
}

/// One part of a pattern other than the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text written as it stands.
    Literal(String),
    /// A value of the date the name is written for.
    Date(DateToken),
    /// The company's abbreviation.
    CompanyAbbr,
    /// The value of the record's field of this name.
    Field(String),
}

/// A checked numbering series pattern: the parts before the number (the prefix, which the
/// counter is kept by), the number's least digit count, and the parts after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesPattern {
    pub(super) text: String,
    pub(super) prefix: Vec<Part>,
    pub(super) digits: u8,
    pub(super) suffix: Vec<Part>,
}

impl SeriesPattern {
    /// Parses `text`, as ERPNext writes series: parts separated by `.`.
    ///
    /// # Errors
    /// A [`PatternError`] naming what is wrong: empty, too long, no `#` run or two, a `#` run
    /// longer than [`MAX_DIGITS`], a `#` inside other text, a malformed field token, a token not
    /// supported yet, or a character a literal may not hold.
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        if text.is_empty() {
            return Err(PatternError::Empty);
        }
        if text.len() > MAX_PATTERN_LENGTH {
            return Err(PatternError::TooLong { limit: MAX_PATTERN_LENGTH });
        }
        let mut prefix = Vec::new();
        let mut suffix = Vec::new();
        let mut digits = None;
        for part in text.split(PART_SEPARATOR).filter(|part| !part.is_empty()) {
            if part.bytes().all(|byte| byte == COUNTER_MARK) {
                if digits.is_some() {
                    return Err(PatternError::TwoCounters);
                }
                digits = Some(counter_width(part)?);
            } else if digits.is_some() {
                suffix.push(parse_part(part)?);
            } else {
                prefix.push(parse_part(part)?);
            }
        }
        let digits = digits.ok_or(PatternError::NoCounter)?;
        Ok(Self { text: text.to_owned(), prefix, digits, suffix })
    }

    /// The pattern as written: what the database keeps the counters under, with the prefix.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The least number of digits the number is written with.
    pub const fn digits(&self) -> u8 {
        self.digits
    }

    /// The parts before the number.
    pub fn prefix_parts(&self) -> &[Part] {
        &self.prefix
    }

    /// The parts after the number.
    pub fn suffix_parts(&self) -> &[Part] {
        &self.suffix
    }

    /// Checks that every name the pattern writes fits the name column while the number has no
    /// more digits than the `#` run. `field_length` gives the most characters a field's value
    /// has, or the error for a field that is missing or cannot go into a name. A company
    /// abbreviation counts as [`MAX_ABBR_LENGTH`].
    ///
    /// # Errors
    /// What `field_length` returns, or [`PatternError::NameTooLong`].
    pub fn check_name_length<F>(&self, field_length: F) -> Result<(), PatternError>
    where
        F: Fn(&str) -> Result<usize, PatternError>,
    {
        let mut length = usize::from(self.digits);
        for part in self.prefix.iter().chain(&self.suffix) {
            let part_length = match part {
                Part::Literal(text) => text.chars().count(),
                Part::Date(token) => usize::from(token.width()),
                Part::CompanyAbbr => MAX_ABBR_LENGTH,
                Part::Field(field) => field_length(field)?,
            };
            length = length.saturating_add(part_length);
        }
        if length > MAX_NAME_LENGTH {
            return Err(PatternError::NameTooLong { length, limit: MAX_NAME_LENGTH });
        }
        Ok(())
    }

    /// A pattern built from its parts, unchecked, for the proofs.
    #[cfg(kani)]
    pub(crate) fn from_parts(prefix: Vec<Part>, digits: u8, suffix: Vec<Part>) -> Self {
        Self { text: String::new(), prefix, digits, suffix }
    }
}

/// The digit count of a run of `#`.
fn counter_width(run: &str) -> Result<u8, PatternError> {
    let too_many = PatternError::TooManyDigits { digits: run.len(), limit: MAX_DIGITS };
    if run.len() > MAX_DIGITS {
        return Err(too_many);
    }
    u8::try_from(run.len()).map_err(|_| too_many)
}

/// One part that is not the number.
fn parse_part(part: &str) -> Result<Part, PatternError> {
    if part.bytes().any(|byte| byte == COUNTER_MARK) {
        return Err(PatternError::MisplacedHash { part: part.to_owned() });
    }
    if part.contains(['{', '}']) {
        return parse_field(part);
    }
    if let Some(token) = DateToken::from_part(part) {
        return Ok(Part::Date(token));
    }
    if part == ABBR_TOKEN {
        return Ok(Part::CompanyAbbr);
    }
    if UNSUPPORTED_TOKENS.contains(&part) {
        return Err(PatternError::UnsupportedToken { part: part.to_owned() });
    }
    if part.chars().all(is_literal_char) {
        Ok(Part::Literal(part.to_owned()))
    } else {
        Err(PatternError::InvalidCharacter { part: part.to_owned() })
    }
}

/// `{field}`, the whole part, with a name that could be a field's.
fn parse_field(part: &str) -> Result<Part, PatternError> {
    let name = part.strip_prefix('{').and_then(|rest| rest.strip_suffix('}'));
    match name {
        Some(name) if is_safe_name(name) => Ok(Part::Field(name.to_owned())),
        _ => Err(PatternError::InvalidField { part: part.to_owned() }),
    }
}

/// A character literal text may hold.
pub(crate) fn is_literal_char(c: char) -> bool {
    c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn literal(text: &str) -> Part {
        Part::Literal(text.to_owned())
    }

    #[test]
    fn parses_the_parts_around_the_number() {
        let pattern = SeriesPattern::parse("SINV-.YYYY.-.#####").unwrap();
        assert_eq!(
            pattern.prefix_parts(),
            [literal("SINV-"), Part::Date(DateToken::Year), literal("-")]
        );
        assert_eq!(pattern.digits(), 5);
        assert!(pattern.suffix_parts().is_empty());
        assert_eq!(pattern.as_str(), "SINV-.YYYY.-.#####");
    }

    #[test]
    fn parses_every_token_and_text_after_the_number() {
        let pattern =
            SeriesPattern::parse("ABBR.-.YY.MM.DD.JJJ.WW.-.{branch}.###.-.{batch_no}.-X").unwrap();
        let date = Part::Date;
        assert_eq!(
            pattern.prefix_parts(),
            [
                Part::CompanyAbbr,
                literal("-"),
                date(DateToken::ShortYear),
                date(DateToken::Month),
                date(DateToken::Day),
                date(DateToken::DayOfYear),
                date(DateToken::Week),
                literal("-"),
                Part::Field("branch".to_owned()),
            ]
        );
        assert_eq!(pattern.digits(), 3);
        assert_eq!(
            pattern.suffix_parts(),
            [literal("-"), Part::Field("batch_no".to_owned()), literal("-X")]
        );
    }

    #[test]
    fn skips_empty_parts_as_frappe_does() {
        let pattern = SeriesPattern::parse("..ACC-..####.").unwrap();
        assert_eq!(pattern.prefix_parts(), [literal("ACC-")]);
        assert_eq!(pattern.digits(), 4);
    }

    #[test]
    fn refuses_each_bad_pattern() {
        let long = format!("{}.#", "A".repeat(MAX_PATTERN_LENGTH));
        let cases = [
            ("", PatternError::Empty),
            ("...", PatternError::NoCounter),
            ("SINV-.YYYY.-", PatternError::NoCounter),
            (long.as_str(), PatternError::TooLong { limit: MAX_PATTERN_LENGTH }),
            ("A.##.-.###", PatternError::TwoCounters),
            ("A.####################", PatternError::TooManyDigits { digits: 20, limit: 19 }),
            ("A-##", PatternError::MisplacedHash { part: "A-##".to_owned() }),
            ("A.#{x}.##", PatternError::MisplacedHash { part: "#{x}".to_owned() }),
            ("acc-.###", PatternError::InvalidCharacter { part: "acc-".to_owned() }),
            ("A/B.###", PatternError::InvalidCharacter { part: "A/B".to_owned() }),
            ("A B.###", PatternError::InvalidCharacter { part: "A B".to_owned() }),
            ("{Bad Field}.###", PatternError::InvalidField { part: "{Bad Field}".to_owned() }),
            ("{x.###", PatternError::InvalidField { part: "{x".to_owned() }),
            ("A{x}.###", PatternError::InvalidField { part: "A{x}".to_owned() }),
            ("{}.###", PatternError::InvalidField { part: "{}".to_owned() }),
            ("FY.-.###", PatternError::UnsupportedToken { part: "FY".to_owned() }),
            ("TFY.-.###", PatternError::UnsupportedToken { part: "TFY".to_owned() }),
            ("timestamp.###", PatternError::UnsupportedToken { part: "timestamp".to_owned() }),
        ];
        for (text, expected) in cases {
            assert_eq!(SeriesPattern::parse(text), Err(expected), "{text:?}");
        }
    }

    #[test]
    fn accepts_the_longest_number_run() {
        let pattern = SeriesPattern::parse("A.###################").unwrap();
        assert_eq!(usize::from(pattern.digits()), MAX_DIGITS);
    }

    fn no_fields(field: &str) -> Result<usize, PatternError> {
        Err(PatternError::UnknownField { field: field.to_owned() })
    }

    #[test]
    fn checks_the_longest_name_against_the_column() {
        // The abbreviation counts as its longest (10) though its token is 4 characters, so a name
        // can be longer than its pattern: 124 literal characters, `-`, 10 and 5 digits make 140.
        let fits = format!("{}-.ABBR.#####", "A".repeat(124));
        SeriesPattern::parse(&fits).unwrap().check_name_length(no_fields).unwrap();
        let over = format!("{}-.ABBR.######", "A".repeat(124));
        assert_eq!(
            SeriesPattern::parse(&over).unwrap().check_name_length(no_fields),
            Err(PatternError::NameTooLong { length: 141, limit: MAX_NAME_LENGTH })
        );
    }

    #[test]
    fn counts_abbreviations_and_fields_at_their_longest() {
        let pattern = SeriesPattern::parse("ABBR.-.{code}.-.#####").unwrap();
        let length = |field: &str| if field == "code" { Ok(100) } else { no_fields(field) };
        // 10 + 1 + 100 + 1 + 5 = 117.
        pattern.check_name_length(length).unwrap();
        let too_long = |_: &str| Ok(124);
        assert_eq!(
            pattern.check_name_length(too_long),
            Err(PatternError::NameTooLong { length: 141, limit: MAX_NAME_LENGTH })
        );
        let unknown = SeriesPattern::parse("{nope}.###").unwrap().check_name_length(no_fields);
        assert_eq!(unknown, Err(PatternError::UnknownField { field: "nope".to_owned() }));
    }
}
