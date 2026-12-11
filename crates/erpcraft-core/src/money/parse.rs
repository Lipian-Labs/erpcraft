// SPDX-License-Identifier: AGPL-3.0-only
//! Reading an amount typed by a person into minor units, without floating point. Strict: group
//! separators are either left out or all in their places, and more decimals than the currency
//! has is an error, never rounding.
//!
//! Reading has two halves, so each has its own proof (`proofs.rs`): [`Reading::scan`] turns the text into
//! decimal digits, a byte position at a time and touching bytes only, and [`number`] turns
//! digits into the amount.

use erpcraft_ledger_kernel::MAX_AMOUNT;

use super::number_format::{Grouping, NumberFormat, SPACES};
use super::write::MAX_SEPARATOR;
use super::{MAX_SCALE, MoneyError, Scale};

/// The decimal digits of `MAX_AMOUNT`: an amount with more is too large whatever they are.
pub(crate) const AMOUNT_DIGITS: usize = 25;
const TEN: u128 = 10;
/// The bits one packed decimal digit takes.
const DIGIT_BITS: u32 = 4;
const DIGIT_MASK: u128 = 0xF;
/// Where the most significant of [`AMOUNT_DIGITS`] packed digits starts.
const TOP_DIGIT: u32 = DIGIT_BITS * (AMOUNT_DIGITS as u32 - 1);

/// Decimal digits, least significant first, packed four bits each into one integer
/// (binary-coded decimal): reading then moves digits with a shift, and never multiplies.
/// Only the first [`AMOUNT_DIGITS`] digits fit.
#[cfg(any(test, kani))]
pub(crate) fn pack(digits: &[u8]) -> u128 {
    let mut packed = 0u128;
    for &digit in digits.iter().take(AMOUNT_DIGITS).rev() {
        packed = packed.wrapping_shl(DIGIT_BITS) | u128::from(digit);
    }
    packed
}

/// Whether `rest` starts with `separator`, which is not empty. A separator has at most
/// [`MAX_SEPARATOR`] bytes, and looking at no more keeps the loop short for the proofs
/// (`starts_with` on slices is a `memcmp` they unroll to their full bound every time).
fn starts_with(rest: &[u8], separator: &str) -> bool {
    let separator = separator.as_bytes();
    !separator.is_empty()
        && (0..MAX_SEPARATOR).all(|i| match separator.get(i) {
            Some(byte) => rest.get(i) == Some(byte),
            None => true,
        })
}

/// The digits a group between two separators has, and the most a group may have.
const GROUP: usize = 3;
/// The digits an Indian group has, apart from the last one.
const INDIAN_GROUP: usize = 2;

/// One reading, a byte position at a time: the format, the scale, and what was found so far.
pub(crate) struct Reading<'a> {
    format: &'a NumberFormat,
    /// Whether the format groups with a space, so any of [`SPACES`] counts as its separator.
    any_space: bool,
    places: usize,
    /// The amount's decimal digits in minor units so far, packed (see [`pack`]).
    pub(crate) digits: u128,
    /// Digits in the integer part.
    integer_digits: usize,
    /// Digits since the last group separator (or the start).
    group: usize,
    /// Group separators so far, and where the last one is.
    separators: usize,
    last_separator: usize,
    /// Decimals so far; `None` before the decimal separator.
    decimals: Option<usize>,
}

impl<'a> Reading<'a> {
    pub(crate) fn new(scale: Scale, format: &'a NumberFormat) -> Self {
        Self {
            format,
            any_space: format.group_is_space(),
            places: usize::from(scale.places()),
            digits: 0,
            integer_digits: 0,
            group: 0,
            separators: 0,
            last_separator: 0,
            decimals: None,
        }
    }

    /// Makes `digit` the least significant one, moving the others up. A digit other than zero
    /// has no room to move past [`AMOUNT_DIGITS`].
    fn shift_in(&mut self, digit: u8) -> Result<(), MoneyError> {
        if self.digits.wrapping_shr(TOP_DIGIT) != 0 {
            return Err(MoneyError::AmountTooLarge);
        }
        self.digits = self.digits.wrapping_shl(DIGIT_BITS) | u128::from(digit);
        Ok(())
    }

    /// The length of a group separator at the start of `rest`, if one is there.
    fn group_len(&self, rest: &[u8]) -> Option<usize> {
        let group = self.format.group();
        if starts_with(rest, group) {
            return Some(group.len());
        }
        if self.any_space {
            return SPACES.iter().find(|space| starts_with(rest, space)).map(|space| space.len());
        }
        None
    }

    /// Takes what starts at byte `at` (`rest` is the text from there) and says how long it is.
    fn take(&mut self, rest: &[u8], at: usize) -> Result<usize, MoneyError> {
        match rest.first() {
            Some(&byte) if byte.is_ascii_digit() => {
                self.digit(byte.saturating_sub(b'0'), at)?;
                return Ok(1);
            }
            _ if self.decimals.is_some() => return Err(MoneyError::InvalidCharacter { at }),
            _ => {}
        }
        if let Some(len) = self.group_len(rest) {
            self.separator(at)?;
            return Ok(len);
        }
        if self.integer_digits == 0 {
            return Err(MoneyError::MissingDigits);
        }
        if starts_with(rest, self.format.decimal()) {
            self.end_integer()?;
            self.decimals = Some(0);
            return Ok(self.format.decimal().len());
        }
        Err(MoneyError::InvalidCharacter { at })
    }

    /// Takes the digit at byte `at`.
    fn digit(&mut self, digit: u8, at: usize) -> Result<(), MoneyError> {
        match self.decimals {
            Some(decimals) if decimals >= self.places => {
                // `places` is a scale's, so it fits a u8.
                return Err(MoneyError::TooManyDecimals { places: self.places as u8 });
            }
            Some(decimals) => self.decimals = Some(decimals.saturating_add(1)),
            // After a separator no group has more than three digits.
            None if self.separators > 0 && self.group >= GROUP => {
                return Err(MoneyError::MisplacedGroupSeparator { at });
            }
            None => {
                self.group = self.group.saturating_add(1);
                self.integer_digits = self.integer_digits.saturating_add(1);
            }
        }
        self.shift_in(digit)
    }

    /// Takes the group separator at byte `at`, checking the group it closes: the first may be
    /// short, the others are whole.
    fn separator(&mut self, at: usize) -> Result<(), MoneyError> {
        let whole = match self.format.grouping() {
            Grouping::None => 0,
            Grouping::Thousands => GROUP,
            Grouping::Indian => INDIAN_GROUP,
        };
        let fits = if self.separators == 0 { self.group <= whole } else { self.group == whole };
        if self.group == 0 || !fits {
            return Err(MoneyError::MisplacedGroupSeparator { at });
        }
        self.separators = self.separators.saturating_add(1);
        self.last_separator = at;
        self.group = 0;
        Ok(())
    }

    /// Checks the integer part at its end: it has a digit, and after any separator its last
    /// group has three.
    fn end_integer(&self) -> Result<(), MoneyError> {
        if self.integer_digits == 0 {
            return Err(MoneyError::MissingDigits);
        }
        if self.separators > 0 && self.group != GROUP {
            return Err(MoneyError::MisplacedGroupSeparator { at: self.last_separator });
        }
        Ok(())
    }

    /// Ends the reading: checks the last part and fills the decimals left out with zeros.
    fn finish(&mut self) -> Result<(), MoneyError> {
        let decimals = match self.decimals {
            None => {
                self.end_integer()?;
                0
            }
            Some(0) => return Err(MoneyError::MissingDigits),
            Some(decimals) => decimals,
        };
        for place in 0..usize::from(MAX_SCALE) {
            if decimals <= place && place < self.places {
                self.shift_in(0)?;
            }
        }
        Ok(())
    }

    /// Reads `bytes` (already trimmed) in one pass: leaves the amount's digits in `digits` and
    /// says whether a minus sign leads. The digits go by `&mut self`, not through the `Result`,
    /// which the proofs follow far more cheaply.
    pub(crate) fn scan(&mut self, bytes: &[u8]) -> Result<bool, MoneyError> {
        if bytes.is_empty() {
            return Err(MoneyError::Empty);
        }
        let negative = bytes.first() == Some(&b'-');
        // Bytes still to pass over: the sign, then the rest of a separator longer than one byte.
        let mut skip = usize::from(negative);
        // The first error is kept and returned after the loop, which so has one way out: the
        // proofs unroll the loop, and a way out of every round costs them far more.
        let mut outcome = Ok(());
        for at in 0..bytes.len() {
            if outcome.is_err() {
                continue;
            }
            if let Some(left) = skip.checked_sub(1) {
                skip = left;
                continue;
            }
            match self.take(bytes.get(at..).unwrap_or_default(), at) {
                Ok(len) => skip = len.saturating_sub(1),
                Err(error) => outcome = Err(error),
            }
        }
        outcome?;
        self.finish()?;
        Ok(negative)
    }
}

/// The number whose decimal digits are packed in `digits` (see [`pack`]). [`AMOUNT_DIGITS`]
/// digits never reach `u128::MAX`.
pub(crate) fn number(digits: u128) -> u128 {
    let mut value = 0u128;
    let mut shift = TOP_DIGIT;
    for _ in 0..AMOUNT_DIGITS {
        let digit = digits.wrapping_shr(shift) & DIGIT_MASK;
        value = value.saturating_mul(TEN).saturating_add(digit);
        shift = shift.saturating_sub(DIGIT_BITS);
    }
    value
}

/// Reads `bytes` (already trimmed) as an amount at `scale` in `format`.
pub(crate) fn parse_bytes(
    bytes: &[u8],
    scale: Scale,
    format: &NumberFormat,
) -> Result<i128, MoneyError> {
    let mut reading = Reading::new(scale, format);
    let negative = reading.scan(bytes)?;
    // More than MAX_AMOUNT does not fit; what does, fits an i128 either way round.
    let magnitude = i128::try_from(number(reading.digits))
        .ok()
        .filter(|&magnitude| magnitude <= MAX_AMOUNT)
        .ok_or(MoneyError::AmountTooLarge)?;
    Ok(if negative { magnitude.saturating_neg() } else { magnitude })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str, places: u8, format: &NumberFormat) -> Result<i128, MoneyError> {
        parse_bytes(text.as_bytes(), Scale::new(places).unwrap(), format)
    }

    #[test]
    fn reads_what_people_type() {
        let us = &NumberFormat::EN_US;
        assert_eq!(parse("1,234,567.89", 2, us), Ok(123_456_789));
        assert_eq!(parse("1234567.89", 2, us), Ok(123_456_789));
        assert_eq!(parse("-12.5", 2, us), Ok(-1_250));
        assert_eq!(parse("12", 2, us), Ok(1_200));
        assert_eq!(parse("0.07", 2, us), Ok(7));
        assert_eq!(parse("1.234.567,89", 2, &NumberFormat::DE_DE), Ok(123_456_789));
        assert_eq!(parse("12,34,567.89", 2, &NumberFormat::EN_IN), Ok(123_456_789));
        assert_eq!(parse("1000", 0, us), Ok(1_000));
    }

    #[test]
    fn a_typed_space_counts_where_the_locale_groups_with_a_space() {
        assert_eq!(parse("1 234,5", 2, &NumberFormat::FR_FR), Ok(123_450));
        assert_eq!(parse("1\u{A0}234,5", 2, &NumberFormat::FR_FR), Ok(123_450));
        assert!(parse("1 234.5", 2, &NumberFormat::EN_US).is_err());
    }

    #[test]
    fn too_many_decimals_is_an_error_not_rounding() {
        assert_eq!(
            parse("1.005", 2, &NumberFormat::EN_US),
            Err(MoneyError::TooManyDecimals { places: 2 })
        );
        assert_eq!(
            parse("1.5", 0, &NumberFormat::EN_US),
            Err(MoneyError::TooManyDecimals { places: 0 })
        );
    }

    #[test]
    fn misplaced_groups_are_refused() {
        let us = &NumberFormat::EN_US;
        for text in ["1,23.00", "12,345,67", ",123", "1,,234", "1,234,", "1234,567", "12,34,567"] {
            assert!(
                matches!(parse(text, 2, us), Err(MoneyError::MisplacedGroupSeparator { .. })),
                "{text}: {:?}",
                parse(text, 2, us)
            );
        }
    }

    #[test]
    fn malformed_text_is_refused() {
        let us = &NumberFormat::EN_US;
        assert_eq!(parse("", 2, us), Err(MoneyError::Empty));
        assert_eq!(parse("-", 2, us), Err(MoneyError::MissingDigits));
        assert_eq!(parse(".5", 2, us), Err(MoneyError::MissingDigits));
        assert_eq!(parse("1.", 2, us), Err(MoneyError::MissingDigits));
        assert_eq!(parse("1.2x", 2, us), Err(MoneyError::InvalidCharacter { at: 3 }));
        assert_eq!(parse("1e5", 2, us), Err(MoneyError::InvalidCharacter { at: 1 }));
        assert_eq!(parse("--1", 2, us), Err(MoneyError::MissingDigits));
    }

    #[test]
    fn packed_digits_give_their_number() {
        assert_eq!(number(pack(&[9, 8, 7])), 789);
        assert_eq!(number(pack(&[0; 40])), 0);
        assert_eq!(number(pack(&[9; AMOUNT_DIGITS])), 10u128.pow(25) - 1);
    }

    #[test]
    fn the_kernels_limit_has_amount_digits_digits() {
        assert_eq!(MAX_AMOUNT.to_string().len(), AMOUNT_DIGITS);
    }

    #[test]
    fn leading_zeros_do_not_count_towards_the_limit() {
        let zeros = "0".repeat(40);
        assert_eq!(parse(&format!("{zeros}12.5"), 2, &NumberFormat::PLAIN), Ok(1_250));
    }

    #[test]
    fn amounts_past_the_kernels_limit_are_refused() {
        let max = MAX_AMOUNT.to_string();
        assert_eq!(parse(&max, 0, &NumberFormat::PLAIN), Ok(MAX_AMOUNT));
        assert_eq!(parse(&format!("-{max}"), 0, &NumberFormat::PLAIN), Ok(-MAX_AMOUNT));
        assert_eq!(
            parse(&format!("{max}1"), 0, &NumberFormat::PLAIN),
            Err(MoneyError::AmountTooLarge)
        );
        assert_eq!(parse(&max, 1, &NumberFormat::PLAIN), Err(MoneyError::AmountTooLarge));
        let above = (MAX_AMOUNT + 1).to_string();
        assert_eq!(parse(&above, 0, &NumberFormat::PLAIN), Err(MoneyError::AmountTooLarge));
        assert_eq!(
            parse(&format!("-{above}"), 0, &NumberFormat::PLAIN),
            Err(MoneyError::AmountTooLarge)
        );
    }
}
