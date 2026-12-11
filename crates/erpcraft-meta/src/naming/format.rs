// SPDX-License-Identifier: GPL-3.0-only
// Ported from ERPNext (erpnext/accounts/utils.py: parse_naming_series_variable),
// Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
// Ported from the Frappe framework (frappe/model/naming.py: parse_naming_series, getseries,
// NamingSeries.get_prefix, revert_series_if_last),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! Writing a name with a pattern, and reading one back.
//!
//! As in Frappe, the prefix is everything before the number, filled in; the counter is kept per
//! prefix (ERPCraft: per tenant, pattern and prefix), so `SINV-.YYYY.-.#####` starts again at 1
//! each year. Text after the number is written too but does not choose the counter. The number
//! is padded with zeros to the `#` count, and written in full when it is wider (Frappe's `%0Nd`).
//!
//! Reading a name back takes the same context it was written with: the prefix and the text after
//! the number are filled in again and must match exactly, and what lies between must be a number
//! as this pattern writes it. So a field value or abbreviation that ends in digits can't be taken
//! for part of the number. Frappe's `revert_series_if_last` reads the prefix's length off the
//! filled pattern in the same way.

use super::counter::{read_digits, write_digits};
use super::date::SeriesDate;
use super::error::NameError;
use super::pattern::{MAX_ABBR_LENGTH, MAX_NAME_LENGTH, Part, SeriesPattern};

/// The token named in errors about the company abbreviation.
const ABBR_TOKEN: &str = "ABBR";

/// What a pattern's tokens are filled from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesContext<'ctx> {
    /// The date the name is written for: the posting or transaction date, or today in the
    /// company's time zone, as the caller decides.
    pub date: SeriesDate,
    /// The company's abbreviation, for `ABBR`.
    pub company_abbr: Option<&'ctx str>,
    /// Field values as text, `(field, value)`, for `{field}` tokens: an int in decimal, a date
    /// as `YYYY-MM-DD`. The first pair for a field is used.
    pub fields: &'ctx [(&'ctx str, &'ctx str)],
}

impl SeriesContext<'_> {
    /// A context with only a date: enough for a pattern without `ABBR` or field tokens.
    pub const fn on(date: SeriesDate) -> Self {
        Self { date, company_abbr: None, fields: &[] }
    }
}

/// A name written by a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesName {
    /// The filled prefix the counter is kept by.
    pub prefix: String,
    /// The whole name.
    pub name: String,
}

/// A name read back: the prefix it was counted under and its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedName {
    /// The filled prefix.
    pub prefix: String,
    /// The number.
    pub number: u64,
}

impl SeriesPattern {
    /// The prefix for `context`: the key, with the tenant and the pattern, that the next
    /// number is taken under (`numbering_series_next` in `erpcraft-db`).
    ///
    /// # Errors
    /// A missing or unusable value for a token ([`NameError::MissingField`],
    /// [`NameError::MissingAbbr`], [`NameError::AbbrTooLong`], [`NameError::InvalidValue`]), or a
    /// prefix too long for the name column.
    pub fn prefix(&self, context: &SeriesContext<'_>) -> Result<String, NameError> {
        let prefix = fill(&self.prefix, context)?;
        check_length(&prefix)?;
        Ok(prefix)
    }

    /// The name with number `number` for `context`, and its prefix.
    ///
    /// # Errors
    /// As [`SeriesPattern::prefix`]; [`NameError::CounterOutOfRange`] past the largest counter;
    /// [`NameError::NameTooLong`] when the name would not fit the name column (a number wider
    /// than the `#` run can make it so).
    pub fn format(
        &self,
        context: &SeriesContext<'_>,
        number: u64,
    ) -> Result<SeriesName, NameError> {
        let prefix = fill(&self.prefix, context)?;
        let suffix = fill(&self.suffix, context)?;
        let digits = write_digits(number, self.digits)?;
        let mut name = prefix.clone();
        digits.push_to(&mut name);
        name.push_str(&suffix);
        check_length(&name)?;
        Ok(SeriesName { prefix, name })
    }

    /// Reads `name`, written with this pattern for `context`, back into its prefix and number.
    ///
    /// # Errors
    /// As [`SeriesPattern::prefix`] for the context; [`NameError::PrefixMismatch`] or
    /// [`NameError::SuffixMismatch`] when the name does not hold the filled text around the
    /// number; [`NameError::NumberMismatch`] when the rest is not a number this pattern writes.
    pub fn parse_name(
        &self,
        name: &str,
        context: &SeriesContext<'_>,
    ) -> Result<ParsedName, NameError> {
        let prefix = fill(&self.prefix, context)?;
        let suffix = fill(&self.suffix, context)?;
        let text = number_text(name.as_bytes(), prefix.as_bytes(), suffix.as_bytes())?;
        let number = read_digits(text, self.digits).ok_or(NameError::NumberMismatch)?;
        Ok(ParsedName { prefix, number })
    }
}

/// What lies between `prefix` and `suffix` in `name`, both matched exactly: where the number
/// goes. Bytes, not characters, so the Kani proof (`proofs.rs`) needs no `String`; the prefix and
/// suffix are whole strings, so what is left is whole characters too.
pub(super) fn number_text<'name>(
    name: &'name [u8],
    prefix: &[u8],
    suffix: &[u8],
) -> Result<&'name [u8], NameError> {
    let rest = name.strip_prefix(prefix).ok_or(NameError::PrefixMismatch)?;
    rest.strip_suffix(suffix).ok_or(NameError::SuffixMismatch)
}

/// `parts`, filled from `context`.
fn fill(parts: &[Part], context: &SeriesContext<'_>) -> Result<String, NameError> {
    let mut out = String::new();
    for part in parts {
        match part {
            Part::Literal(text) => out.push_str(text),
            Part::Date(token) => {
                let digits = write_digits(u64::from(token.value(context.date)), token.width())?;
                digits.push_to(&mut out);
            }
            Part::CompanyAbbr => out.push_str(abbr(context)?),
            Part::Field(field) => out.push_str(field_value(context, field)?),
        }
    }
    Ok(out)
}

/// The company abbreviation, at most [`MAX_ABBR_LENGTH`] characters and free of control
/// characters.
fn abbr<'ctx>(context: &SeriesContext<'ctx>) -> Result<&'ctx str, NameError> {
    let abbr = context.company_abbr.ok_or(NameError::MissingAbbr)?;
    if abbr.chars().count() > MAX_ABBR_LENGTH {
        return Err(NameError::AbbrTooLong { limit: MAX_ABBR_LENGTH });
    }
    checked_value(ABBR_TOKEN, abbr)
}

/// The value of `field`, free of control characters.
fn field_value<'ctx>(context: &SeriesContext<'ctx>, field: &str) -> Result<&'ctx str, NameError> {
    let value = context
        .fields
        .iter()
        .find(|(name, _)| *name == field)
        .map(|(_, value)| *value)
        .ok_or_else(|| NameError::MissingField { field: field.to_owned() })?;
    checked_value(field, value)
}

fn checked_value<'value>(token: &str, value: &'value str) -> Result<&'value str, NameError> {
    if value.chars().any(char::is_control) {
        return Err(NameError::InvalidValue { token: token.to_owned() });
    }
    Ok(value)
}

/// Refuses text longer than the name column.
fn check_length(text: &str) -> Result<(), NameError> {
    let length = text.chars().count();
    if length > MAX_NAME_LENGTH {
        return Err(NameError::NameTooLong { length, limit: MAX_NAME_LENGTH });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX_COUNTER: u64 = crate::naming::MAX_COUNTER;

    fn pattern(text: &str) -> SeriesPattern {
        SeriesPattern::parse(text).unwrap()
    }

    fn on(year: u16, month: u8, day: u8) -> SeriesContext<'static> {
        SeriesContext::on(SeriesDate::new(year, month, day).unwrap())
    }

    #[test]
    fn writes_the_name_and_its_prefix() {
        let name = pattern("SINV-.YYYY.-.#####").format(&on(2026, 12, 10), 42).unwrap();
        assert_eq!(
            name,
            SeriesName { prefix: "SINV-2026-".into(), name: "SINV-2026-00042".into() }
        );
    }

    #[test]
    fn the_year_changes_the_prefix() {
        let series = pattern("SINV-.YY.-.####");
        let last = series.format(&on(2026, 12, 31), 17).unwrap();
        let first = series.format(&on(2027, 1, 1), 1).unwrap();
        assert_eq!((last.prefix.as_str(), last.name.as_str()), ("SINV-26-", "SINV-26-0017"));
        assert_eq!((first.prefix.as_str(), first.name.as_str()), ("SINV-27-", "SINV-27-0001"));
        let undated = pattern("ACC-.####");
        assert_eq!(undated.prefix(&on(2026, 12, 31)), undated.prefix(&on(2027, 1, 1)));
    }

    #[test]
    fn fills_every_date_token() {
        let name = pattern("YYYY.YY.MM.DD.-.JJJ.-.WW.-.#").format(&on(2026, 3, 5), 1).unwrap();
        assert_eq!(name.name, "2026260305-064-10-1");
    }

    #[test]
    fn a_number_wider_than_the_run_is_written_in_full() {
        let series = pattern("A-.###");
        assert_eq!(series.format(&on(2026, 1, 1), 999).unwrap().name, "A-999");
        assert_eq!(series.format(&on(2026, 1, 1), 1_000).unwrap().name, "A-1000");
        let largest = series.format(&on(2026, 1, 1), MAX_COUNTER).unwrap();
        assert_eq!(largest.name, "A-9223372036854775807");
        assert_eq!(
            series.format(&on(2026, 1, 1), MAX_COUNTER + 1),
            Err(NameError::CounterOutOfRange { number: MAX_COUNTER + 1 })
        );
    }

    #[test]
    fn fills_the_abbreviation_and_fields_and_text_after_the_number() {
        let fields = [("branch", "NORTH"), ("line", "7")];
        let context = SeriesContext {
            date: SeriesDate::new(2026, 12, 10).unwrap(),
            company_abbr: Some("ACME"),
            fields: &fields,
        };
        let name = pattern("ABBR.-.{branch}.-.####.-.{line}").format(&context, 12).unwrap();
        assert_eq!(
            name,
            SeriesName { prefix: "ACME-NORTH-".into(), name: "ACME-NORTH-0012-7".into() }
        );
        let parsed = pattern("ABBR.-.{branch}.-.####.-.{line}").parse_name(&name.name, &context);
        assert_eq!(parsed, Ok(ParsedName { prefix: "ACME-NORTH-".into(), number: 12 }));
    }

    #[test]
    fn refuses_missing_or_unusable_values() {
        let today = on(2026, 12, 10);
        assert_eq!(pattern("ABBR.-.#").format(&today, 1), Err(NameError::MissingAbbr));
        assert_eq!(
            pattern("{branch}.#").format(&today, 1),
            Err(NameError::MissingField { field: "branch".into() })
        );
        let long_abbr = SeriesContext { company_abbr: Some("ABCDEFGHIJK"), ..today };
        assert_eq!(
            pattern("ABBR.#").prefix(&long_abbr),
            Err(NameError::AbbrTooLong { limit: MAX_ABBR_LENGTH })
        );
        let fields = [("branch", "NO\nRTH")];
        let control = SeriesContext { fields: &fields, ..today };
        assert_eq!(
            pattern("{branch}.#").prefix(&control),
            Err(NameError::InvalidValue { token: "branch".into() })
        );
    }

    #[test]
    fn refuses_a_name_longer_than_the_column() {
        let long = "N".repeat(MAX_NAME_LENGTH);
        let fields = [("code", long.as_str())];
        let context = SeriesContext { fields: &fields, ..on(2026, 1, 1) };
        assert_eq!(
            pattern("{code}.#").format(&context, 1),
            Err(NameError::NameTooLong { length: MAX_NAME_LENGTH + 1, limit: MAX_NAME_LENGTH })
        );
        let short = "N".repeat(MAX_NAME_LENGTH - 3);
        let fields = [("code", short.as_str())];
        let context = SeriesContext { fields: &fields, ..on(2026, 1, 1) };
        assert!(pattern("{code}.###").format(&context, 999).is_ok());
        assert_eq!(
            pattern("{code}.###").format(&context, 1_000),
            Err(NameError::NameTooLong { length: MAX_NAME_LENGTH + 1, limit: MAX_NAME_LENGTH })
        );
    }

    #[test]
    fn reads_back_what_it_writes() {
        let today = on(2026, 12, 10);
        for text in ["SINV-.YYYY.-.#####", "A-.###", "#", "MPS.YY.-.######", "X.##.-9"] {
            let series = pattern(text);
            for number in [0, 1, 99, 999, 1_000, 123_456, MAX_COUNTER] {
                let name = series.format(&today, number).unwrap();
                assert_eq!(
                    series.parse_name(&name.name, &today),
                    Ok(ParsedName { prefix: name.prefix.clone(), number }),
                    "{text} {number}"
                );
            }
        }
    }

    #[test]
    fn refuses_a_name_the_pattern_did_not_write() {
        let series = pattern("SINV-.YYYY.-.###.-X");
        let today = on(2026, 12, 10);
        let cases = [
            ("PINV-2026-001-X", NameError::PrefixMismatch),
            ("SINV-2025-001-X", NameError::PrefixMismatch),
            ("SINV-2026-001-Y", NameError::SuffixMismatch),
            ("SINV-2026-01-X", NameError::NumberMismatch),
            ("SINV-2026-0001-X", NameError::NumberMismatch),
            ("SINV-2026-1a1-X", NameError::NumberMismatch),
            ("SINV-2026--X", NameError::NumberMismatch),
            ("SINV-2026-9223372036854775808-X", NameError::NumberMismatch),
        ];
        for (name, expected) in cases {
            assert_eq!(series.parse_name(name, &today), Err(expected), "{name}");
        }
    }
}
