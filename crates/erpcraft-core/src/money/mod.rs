// SPDX-License-Identifier: AGPL-3.0-only
//! Money as text: [`format_money`] writes an amount in minor units the way a locale writes
//! numbers, and [`parse_money`] reads what a person typed back into minor units. Neither goes
//! through floating point (`docs/plan.md`, "Bounded checking and property tests").
//!
//! What is checked, and how far (the header of `proofs.rs` has the detail): Kani shows that
//! reading any input of up to 28 bytes never panics or overflows, in each built-in format
//! (the `fr_fr` and `fr_ca` proofs are too large for CI's runner and are run by hand); and
//! that reading what was written gives the same amount back, as a text half and an arithmetic
//! half joined by an induction argued by hand. CI runs the text half for the plain format
//! only; for the six formats with grouping it needs more memory than CI has (four have passed
//! on a larger machine, `fr_fr` and `de_ch` have never been run), so for those, and for the
//! two halves together, the round trip rests on the unit tests below.
//!
//! Amounts are `i128` minor units, as the ledger kernel's postings carry them; [`parse_money`]
//! refuses anything past the kernel's `MAX_AMOUNT`.

mod number_format;
mod parse;
#[cfg(kani)]
mod proofs;
mod write;

use erpcraft_ledger_kernel::{CurrencyError, minor_units};

pub use number_format::{Grouping, NumberFormat, NumberFormatError};

/// The most decimal places any ISO 4217 currency has (CLF and UYW have 4).
pub const MAX_SCALE: u8 = 4;

/// How many decimal places an amount's minor units have: 0 to [`MAX_SCALE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale(u8);

impl Scale {
    /// `places` decimal places, or `None` past [`MAX_SCALE`].
    pub const fn new(places: u8) -> Option<Self> {
        if places <= MAX_SCALE { Some(Self(places)) } else { None }
    }

    /// The scale of the ISO 4217 currency with this numeric code.
    ///
    /// # Errors
    /// [`MoneyError::Currency`] for an unknown code or one without minor units (gold, SDR).
    pub fn of_currency(numeric: u16) -> Result<Self, MoneyError> {
        let places = minor_units(numeric).map_err(MoneyError::Currency)?;
        Self::new(places).ok_or(MoneyError::Currency(CurrencyError::NoMinorUnits { numeric }))
    }

    /// The number of decimal places.
    pub const fn places(self) -> u8 {
        self.0
    }
}

/// Why text could not be read as money. Positions are byte offsets into the trimmed text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MoneyError {
    /// There was nothing to read.
    #[error("no amount was given")]
    Empty,
    /// A sign, a decimal separator or the text ended where a digit was needed.
    #[error("a digit is missing")]
    MissingDigits,
    /// A character that is neither a digit nor one of the locale's separators.
    #[error("unexpected character at position {at}")]
    InvalidCharacter {
        /// Byte offset of the character.
        at: usize,
    },
    /// A group separator where the locale puts none, or one missing where it puts one.
    #[error("group separator out of place at position {at}")]
    MisplacedGroupSeparator {
        /// Byte offset of the separator, or of the digit that lacks one.
        at: usize,
    },
    /// More decimals than the currency has.
    #[error("this currency has {places} decimal places")]
    TooManyDecimals {
        /// The currency's decimal places.
        places: u8,
    },
    /// More text than any amount needs.
    #[error("the text is longer than {limit} bytes")]
    TooLong {
        /// The most bytes read: [`MAX_TEXT`].
        limit: usize,
    },
    /// More than the ledger kernel's `MAX_AMOUNT` either way.
    #[error("the amount is larger than any posting may carry")]
    AmountTooLarge,
    /// The currency is unknown or holds no amounts.
    #[error("currency: {0:?}")]
    Currency(CurrencyError),
}

/// Writes `amount` (minor units at `scale`) as `format` writes numbers, with exactly `scale`
/// decimal places and no currency symbol.
pub fn format_amount(amount: i128, scale: Scale, format: &NumberFormat) -> String {
    let mut out = write::Text::new();
    write::write_amount(amount, scale, format, &mut out);
    String::from_utf8_lossy(out.as_bytes()).into_owned()
}

/// The most bytes [`parse_amount`] reads, spaces around the amount included. The longest amount
/// any built-in format writes is 51 bytes, so this leaves room for padding and leading zeros
/// while keeping what one call scans small whatever a caller hands it.
pub const MAX_TEXT: usize = 128;

/// Reads `text` (leading and trailing spaces ignored) as an amount at `scale` in `format`.
///
/// # Errors
/// A [`MoneyError`] saying what is wrong and where; never a rounded amount.
/// [`MoneyError::TooLong`] for more than [`MAX_TEXT`] bytes, which are not looked at.
pub fn parse_amount(text: &str, scale: Scale, format: &NumberFormat) -> Result<i128, MoneyError> {
    if text.len() > MAX_TEXT {
        return Err(MoneyError::TooLong { limit: MAX_TEXT });
    }
    parse::parse_bytes(text.trim().as_bytes(), scale, format)
}

/// Writes `amount` in the currency with ISO 4217 numeric code `currency`.
///
/// # Errors
/// [`MoneyError::Currency`] for an unknown currency or one without minor units.
pub fn format_money(
    amount: i128,
    currency: u16,
    format: &NumberFormat,
) -> Result<String, MoneyError> {
    Ok(format_amount(amount, Scale::of_currency(currency)?, format))
}

/// Reads `text` as an amount in the currency with ISO 4217 numeric code `currency`.
///
/// # Errors
/// [`MoneyError::Currency`] for an unknown currency, otherwise as [`parse_amount`].
pub fn parse_money(text: &str, currency: u16, format: &NumberFormat) -> Result<i128, MoneyError> {
    parse_amount(text, Scale::of_currency(currency)?, format)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USD: u16 = 840;
    const JPY: u16 = 392;
    const BHD: u16 = 48;
    const XAU: u16 = 959;

    #[test]
    fn each_currency_uses_its_own_scale() {
        let us = &NumberFormat::EN_US;
        assert_eq!(format_money(123_456, USD, us), Ok("1,234.56".to_owned()));
        assert_eq!(format_money(123_456, JPY, us), Ok("123,456".to_owned()));
        assert_eq!(format_money(123_456, BHD, us), Ok("123.456".to_owned()));
        assert_eq!(parse_money(" 1,234.56 ", USD, us), Ok(123_456));
        assert_eq!(parse_money("1.5", JPY, us), Err(MoneyError::TooManyDecimals { places: 0 }));
    }

    #[test]
    fn a_currency_without_minor_units_holds_no_amount() {
        assert!(matches!(format_money(1, XAU, &NumberFormat::EN_US), Err(MoneyError::Currency(_))));
        assert!(matches!(parse_money("1", 1, &NumberFormat::EN_US), Err(MoneyError::Currency(_))));
    }

    #[test]
    fn every_iso_scale_fits() {
        for currency in erpcraft_ledger_kernel::CURRENCIES {
            if let Some(places) = currency.minor_units {
                assert!(Scale::new(places).is_some(), "{}", currency.alpha);
            }
        }
    }

    #[test]
    fn text_longer_than_the_limit_is_refused_unread() {
        let padded = format!("{:>width$}", "1.00", width = MAX_TEXT);
        assert_eq!(parse_money(&padded, USD, &NumberFormat::PLAIN), Ok(100));
        let longer = format!("{padded} ");
        let too_long = Err(MoneyError::TooLong { limit: MAX_TEXT });
        assert_eq!(parse_money(&longer, USD, &NumberFormat::PLAIN), too_long);
        let zeros = "0".repeat(1_000_000);
        assert_eq!(parse_money(&zeros, USD, &NumberFormat::PLAIN), too_long);
    }

    /// The whole round trip, around every power of ten the kernel allows: where the number of
    /// digits and of groups changes. Kani proves the arithmetic half, and the text half for the
    /// plain format in CI (`proofs.rs`): for the formats with grouping this test is the check.
    #[test]
    fn writing_then_reading_gives_the_amount_back() {
        let max = erpcraft_ledger_kernel::MAX_AMOUNT;
        let mut amounts = vec![0, 123_456_789, max - 1];
        let mut power = 1i128;
        while power <= max {
            amounts.extend([power - 1, power, power + 1, power * 9, power / 2 * 3]);
            power = power.saturating_mul(10);
        }
        for format in &NumberFormat::ALL {
            for places in 0..=MAX_SCALE {
                let scale = Scale::new(places).unwrap();
                for amount in amounts.iter().flat_map(|&a| [a, -a]).filter(|a| a.abs() <= max) {
                    let text = format_amount(amount, scale, format);
                    assert_eq!(parse_amount(&text, scale, format), Ok(amount), "{text}");
                }
            }
        }
    }
}
