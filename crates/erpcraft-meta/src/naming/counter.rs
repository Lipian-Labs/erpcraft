// SPDX-License-Identifier: AGPL-3.0-only
//! The counter: its range, its step, and its digits in a name, written into a fixed buffer with
//! no allocation so the Kani proofs (`proofs.rs`) can follow every byte.
//!
//! The database keeps the counter in a `BIGINT` with `CHECK (current >= 0)`
//! (`erpcraft-db/migrations/20261213090000_numbering_series.sql`), so a counter is a `u64` no larger
//! than [`MAX_COUNTER`], `i64::MAX`. Nothing wraps: [`next_counter`] refuses to step past the
//! largest value, as Postgres refuses `current + 1` past `i64::MAX` (`22003`,
//! `numeric_value_out_of_range`), and a number wider than the pattern's `#` run is written in full,
//! as Frappe's `%0Nd` does, never cut.

use super::error::NameError;

/// The largest counter value: what the database's `BIGINT` holds.
pub const MAX_COUNTER: u64 = i64::MAX.unsigned_abs();

/// The most digits a counter has: [`MAX_COUNTER`] is `9223372036854775807`, 19 digits. A pattern's
/// `#` run may be at most this long.
pub const MAX_DIGITS: usize = 19;

/// The number after `current`.
///
/// # Errors
/// [`NameError::CounterExhausted`] when `current` is [`MAX_COUNTER`] or more: the counter never
/// wraps.
pub fn next_counter(current: u64) -> Result<u64, NameError> {
    if current >= MAX_COUNTER {
        return Err(NameError::CounterExhausted { current });
    }
    current.checked_add(1).ok_or(NameError::CounterExhausted { current })
}

/// A number's decimal digits, most significant first, right-aligned in a fixed buffer:
/// `bytes[MAX_DIGITS - len..]` are ASCII digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Digits {
    bytes: [u8; MAX_DIGITS],
    len: usize,
}

impl Digits {
    /// The digits, as ASCII.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.bytes.get(MAX_DIGITS.saturating_sub(self.len)..).unwrap_or_default()
    }

    /// Appends the digits to `out`.
    pub(crate) fn push_to(&self, out: &mut String) {
        for &byte in self.as_bytes() {
            out.push(char::from(byte));
        }
    }
}

/// `number` in decimal, padded with zeros to at least `width` digits and wider when it needs
/// more (`7` at width 3 is `007`, `12345` is `12345`): [`decimal_digits`], then [`pad_digits`].
///
/// # Errors
/// [`NameError::CounterOutOfRange`] past [`MAX_COUNTER`]. A `width` past [`MAX_DIGITS`] is
/// treated as [`MAX_DIGITS`]; a parsed pattern never has one.
pub(crate) fn write_digits(number: u64, width: u8) -> Result<Digits, NameError> {
    if number > MAX_COUNTER {
        return Err(NameError::CounterOutOfRange { number });
    }
    let (values, count) = decimal_digits(number);
    Ok(pad_digits(values.get(..count).unwrap_or_default(), width))
}

/// Reads digits written by [`write_digits`] at `width` back into their number:
/// [`scan_digits`], then [`digits_number`].
///
/// Only what [`write_digits`] writes is read: at least `width` ASCII digits, at most
/// [`MAX_DIGITS`], no leading zero beyond the padding (so a number has one spelling), and no
/// more than [`MAX_COUNTER`]. Anything else gives `None`.
pub(crate) fn read_digits(text: &[u8], width: u8) -> Option<u64> {
    let (values, count) = scan_digits(text, width)?;
    let number = digits_number(values.get(..count)?)?;
    (number <= MAX_COUNTER).then_some(number)
}

/// The arithmetic half of writing: the decimal digit values of `number`, least significant
/// first, and how many there are: at least one, and no leading zeros. The slots past the count
/// are zero. A number past [`MAX_COUNTER`] would need more slots than there are; [`write_digits`]
/// refuses one before it gets here.
pub(super) fn decimal_digits(number: u64) -> ([u8; MAX_DIGITS], usize) {
    let mut values = [0u8; MAX_DIGITS];
    let mut rest = number;
    let mut count = 0usize;
    for slot in &mut values {
        if rest == 0 && count > 0 {
            break;
        }
        // `% 10` is below 10, so the cast keeps every bit.
        *slot = (rest % 10) as u8;
        rest /= 10;
        count = count.saturating_add(1);
    }
    (values, count)
}

/// The text half of writing: digit `values` (least significant first, each below 10) as ASCII,
/// most significant first, padded with zeros to at least `width` digits. No arithmetic beyond
/// adding `b'0'` to a value.
pub(super) fn pad_digits(values: &[u8], width: u8) -> Digits {
    let len = values.len().max(usize::from(width)).min(MAX_DIGITS);
    let mut bytes = [b'0'; MAX_DIGITS];
    for (slot, value) in bytes.iter_mut().rev().zip(values) {
        *slot = b'0'.saturating_add(*value);
    }
    Digits { bytes, len }
}

/// The text half of reading: checks that `text` is digits as [`pad_digits`] writes them at
/// `width` (at least `width` of them, at most [`MAX_DIGITS`], no leading zero beyond the
/// padding) and gives their values, least significant first, and how many there are without the
/// padding: at least one. No multiplication.
pub(super) fn scan_digits(text: &[u8], width: u8) -> Option<([u8; MAX_DIGITS], usize)> {
    let width = usize::from(width);
    let len = text.len();
    if len == 0 || len < width || len > MAX_DIGITS {
        return None;
    }
    if len > width && text.first() == Some(&b'0') {
        return None;
    }
    let mut values = [0u8; MAX_DIGITS];
    let mut count = 0usize;
    for (index, (slot, &byte)) in values.iter_mut().zip(text.iter().rev()).enumerate() {
        if !byte.is_ascii_digit() {
            return None;
        }
        *slot = byte.saturating_sub(b'0');
        if *slot != 0 {
            count = index.saturating_add(1);
        }
    }
    Some((values, count.max(1)))
}

/// The arithmetic half of reading: the number whose digit `values` these are (least significant
/// first), put back most significant first. `None` past `u64::MAX`; never wraps.
pub(super) fn digits_number(values: &[u8]) -> Option<u64> {
    let mut number = 0u64;
    for &value in values.iter().rev() {
        number = number.checked_mul(10)?.checked_add(u64::from(value))?;
    }
    Some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(number: u64, width: u8) -> String {
        String::from_utf8(write_digits(number, width).unwrap().as_bytes().to_vec()).unwrap()
    }

    #[test]
    fn pads_to_the_width_and_grows_past_it() {
        assert_eq!(written(7, 3), "007");
        assert_eq!(written(0, 2), "00");
        assert_eq!(written(999, 3), "999");
        assert_eq!(written(1_000, 3), "1000");
        assert_eq!(written(MAX_COUNTER, 1), "9223372036854775807");
        assert_eq!(written(42, 19), "0000000000000000042");
    }

    #[test]
    fn refuses_a_number_past_the_counter() {
        assert_eq!(
            write_digits(MAX_COUNTER + 1, 5),
            Err(NameError::CounterOutOfRange { number: MAX_COUNTER + 1 })
        );
    }

    #[test]
    fn reads_back_what_it_writes() {
        for width in [1, 3, 5, 19] {
            for number in [0, 1, 9, 10, 99, 100, 12_345, 99_999, 100_000, MAX_COUNTER] {
                let digits = write_digits(number, width).unwrap();
                assert_eq!(read_digits(digits.as_bytes(), width), Some(number), "{number}");
            }
        }
    }

    /// The whole round trip, write then read, on the numbers around every power of ten up to
    /// [`MAX_COUNTER`] (where the digit count changes) and at every `#` count. The Kani proofs
    /// check the text and the arithmetic apart (`proofs.rs`); this test runs them together.
    #[test]
    fn writing_then_reading_round_trips_around_every_power_of_ten() {
        let mut numbers = vec![0, MAX_COUNTER - 1, MAX_COUNTER];
        let mut power = 1u64;
        while power <= MAX_COUNTER / 10 {
            numbers.extend([power - 1, power, power + 1, power * 9, power * 10 - 1]);
            power *= 10;
        }
        numbers.extend([power - 1, power, power + 1]);
        for width in 1..=19 {
            for &number in &numbers {
                let digits = write_digits(number, width).unwrap();
                assert!(digits.as_bytes().len() >= usize::from(width));
                assert_eq!(read_digits(digits.as_bytes(), width), Some(number), "{number}");
            }
        }
    }

    #[test]
    fn splits_into_halves_that_meet() {
        assert_eq!(decimal_digits(0), ([0; MAX_DIGITS], 1));
        let (values, count) = decimal_digits(1_207);
        assert_eq!((values.get(..count), count), (Some(&[7, 0, 2, 1][..]), 4));
        assert_eq!(pad_digits(&[7, 0, 2, 1], 6).as_bytes(), b"001207");
        let (values, count) = scan_digits(b"001207", 6).unwrap();
        assert_eq!(values.get(..count), Some(&[7, 0, 2, 1][..]));
        assert_eq!(digits_number(&[7, 0, 2, 1]), Some(1_207));
        assert_eq!(scan_digits(b"000", 3), Some(([0; MAX_DIGITS], 1)));
    }

    #[test]
    fn reads_only_one_spelling_of_each_number() {
        for (text, width) in [
            ("", 1),
            ("07", 3),
            ("0123", 3),
            ("12a", 3),
            ("-12", 3),
            ("9223372036854775808", 1),
            ("99999999999999999999", 1),
        ] {
            assert_eq!(read_digits(text.as_bytes(), width), None, "{text:?}");
        }
        assert_eq!(read_digits(b"007", 3), Some(7));
        assert_eq!(read_digits(b"1234", 3), Some(1_234));
    }

    #[test]
    fn the_step_stops_at_the_largest_counter() {
        assert_eq!(next_counter(0), Ok(1));
        assert_eq!(next_counter(MAX_COUNTER - 1), Ok(MAX_COUNTER));
        for current in [MAX_COUNTER, MAX_COUNTER + 1, u64::MAX] {
            assert_eq!(next_counter(current), Err(NameError::CounterExhausted { current }));
        }
    }
}
