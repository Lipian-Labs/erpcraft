// SPDX-License-Identifier: AGPL-3.0-only
//! Writing an amount in minor units as text, into a fixed buffer: no allocation, so the Kani
//! proofs can follow every byte.

use super::Scale;
use super::number_format::{NumberFormat, is_boundary};

/// The most digits an `i128` magnitude has (`170141183460469231731687303715884105728`).
pub(crate) const MAX_DIGITS: usize = 39;
/// Room for a sign, 39 digits, a group separator of up to 4 bytes between every two digits and a
/// decimal separator of up to 4 bytes: more than any [`NumberFormat`] needs.
pub(crate) const MAX_TEXT: usize = 1 + MAX_DIGITS + 4 * MAX_DIGITS + 4;
/// The most bytes a separator may have to fit [`MAX_TEXT`].
pub(crate) const MAX_SEPARATOR: usize = 4;

/// Text built in place: `bytes[..len]` is always valid UTF-8 written by [`write_amount`].
pub(crate) struct Text {
    bytes: [u8; MAX_TEXT],
    len: usize,
}

impl Text {
    pub(crate) const fn new() -> Self {
        Self { bytes: [0; MAX_TEXT], len: 0 }
    }

    /// The text written so far.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or_default()
    }

    fn push(&mut self, byte: u8) {
        if let Some(slot) = self.bytes.get_mut(self.len) {
            *slot = byte;
            self.len = self.len.saturating_add(1);
        }
    }

    fn push_str(&mut self, s: &str) {
        for &byte in s.as_bytes().iter().take(MAX_SEPARATOR) {
            self.push(byte);
        }
    }
}

/// The decimal digits of `magnitude`, least significant first, padded with zeros to at least
/// `min` digits, and how many there are.
pub(crate) fn digits(mut magnitude: u128, min: usize) -> ([u8; MAX_DIGITS], usize) {
    let mut out = [0u8; MAX_DIGITS];
    let mut count = 0usize;
    for slot in &mut out {
        if magnitude == 0 && count >= min && count > 0 {
            break;
        }
        // `% 10` of a u128 is below 10, so the cast keeps every bit.
        *slot = (magnitude % 10) as u8;
        magnitude /= 10;
        count = count.saturating_add(1);
    }
    (out, count)
}

/// Writes `amount` (minor units at `scale`) as `format` writes numbers: `-`, the integer part
/// with its group separators, then the decimal separator and exactly `scale` digits.
pub(crate) fn write_amount(amount: i128, scale: Scale, format: &NumberFormat, out: &mut Text) {
    let places = usize::from(scale.places());
    let (digits, count) = digits(amount.unsigned_abs(), places.saturating_add(1));
    write_digits(amount < 0, digits.get(..count).unwrap_or_default(), scale, format, out);
}

/// Writes a number given as its decimal `digits`, least significant first, of which the last
/// `scale` are decimals: the text half of [`write_amount`], apart from the arithmetic so each
/// half has its own proof.
pub(crate) fn write_digits(
    negative: bool,
    digits: &[u8],
    scale: Scale,
    format: &NumberFormat,
    out: &mut Text,
) {
    let integer_digits = digits.len().saturating_sub(usize::from(scale.places()));
    if negative {
        out.push(b'-');
    }
    // Most significant first.
    for (j, &digit) in digits.iter().rev().enumerate() {
        if j == integer_digits {
            out.push_str(format.decimal());
        } else if j < integer_digits
            && is_boundary(format.grouping(), integer_digits.saturating_sub(j), j == 0)
        {
            out.push_str(format.group());
        }
        out.push(b'0'.saturating_add(digit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(amount: i128, places: u8, format: &NumberFormat) -> String {
        let mut out = Text::new();
        write_amount(amount, Scale::new(places).unwrap(), format, &mut out);
        String::from_utf8(out.as_bytes().to_vec()).unwrap()
    }

    #[test]
    fn each_format_writes_as_its_locale_does() {
        let amount = -123_456_789;
        assert_eq!(text(amount, 2, &NumberFormat::PLAIN), "-1234567.89");
        assert_eq!(text(amount, 2, &NumberFormat::EN_US), "-1,234,567.89");
        assert_eq!(text(amount, 2, &NumberFormat::DE_DE), "-1.234.567,89");
        assert_eq!(text(amount, 2, &NumberFormat::FR_FR), "-1\u{202F}234\u{202F}567,89");
        assert_eq!(text(amount, 2, &NumberFormat::DE_CH), "-1\u{2019}234\u{2019}567.89");
        assert_eq!(text(amount, 2, &NumberFormat::EN_IN), "-12,34,567.89");
    }

    #[test]
    fn scale_sets_the_decimal_places() {
        assert_eq!(text(5, 2, &NumberFormat::EN_US), "0.05");
        assert_eq!(text(0, 3, &NumberFormat::EN_US), "0.000");
        assert_eq!(text(1_000, 0, &NumberFormat::EN_US), "1,000");
        assert_eq!(text(-7, 4, &NumberFormat::EN_US), "-0.0007");
    }

    #[test]
    fn the_extremes_fit() {
        assert_eq!(text(i128::MIN, 0, &NumberFormat::PLAIN), i128::MIN.to_string());
        assert_eq!(text(i128::MAX, 0, &NumberFormat::PLAIN), i128::MAX.to_string());
        let longest = text(i128::MIN, 4, &NumberFormat::FR_FR);
        assert!(longest.len() < MAX_TEXT, "{} bytes", longest.len());
    }
}
