// SPDX-License-Identifier: AGPL-3.0-only
//! Kani proofs for numbering series (`docs/plan.md`, "Bounded checking and property tests").
//!
//! # Writing a number and reading it back gives the same number
//!
//! Writing is `decimal_digits` (the number's digit values) then `pad_digits` (the text); reading
//! is `scan_digits` (the text's digit values) then `digits_number` (their number), all in
//! `counter.rs`. A solver given all four at once did not finish: inverting 19 rounds of `/ 10`
//! and `% 10` on a 64-bit number against 19 rounds of `* 10 +` ran for half an hour without an
//! answer. So, as for money (`erpcraft-core/src/money/proofs.rs`), the text and the arithmetic are
//! proven apart:
//!
//! 1. **Text**, in [`text`]: any digit values that `decimal_digits` can give (1 to `MAX_DIGITS`
//!    of them, each below 10, zeros past the count, no leading zero), written by `pad_digits` at
//!    any `#` count and read by `scan_digits` at the same count, come back as the same values and
//!    count. No division or multiplication is involved.
//! 2. **Arithmetic**, in [`arithmetic`]: `decimal_digits` of any counter value gives such values,
//!    so step 1 covers it; and taking a digit off a number (`/ 10`, `% 10`, one round of
//!    `decimal_digits`) is undone exactly by putting it back with checked operations
//!    (`checked_mul(10)` then `checked_add`, one round of `digits_number`), which never fails
//!    there. No loop in that one.
//!
//! Kani does not check the induction over the digits that joins the halves: `digits_number` puts
//! back, most significant first, exactly the digits that `decimal_digits` took off, least
//! significant first, so by the last step it ends at the number it started from; and
//! `read_digits`'s last check (at most `MAX_COUNTER`) passes because that number is the counter
//! value that was written. The unit test
//! `counter::tests::writing_then_reading_round_trips_around_every_power_of_ten` runs the whole
//! round trip, at every `#` count, on the numbers around every power of ten up to `MAX_COUNTER`.
//!
//! Also in [`arithmetic`], untouched by the split: reading any 20 bytes never gives a number past
//! `MAX_COUNTER` and never overflows on the way, and the counter step never wraps.
//!
//! # A whole name
//!
//! Reading a name back first takes what lies between the filled prefix and suffix
//! (`number_text` in `format.rs`), then reads that as digits (above). In [`name`]:
//!
//! - `the_number_text_is_found_between_the_prefix_and_suffix` (in CI): for any prefix and suffix
//!   of up to [`MAX_AROUND`] bytes and any number text of up to `MAX_DIGITS` bytes, laid end to
//!   end in a fixed buffer, `number_text` gives back exactly the number text. Any bytes, so it
//!   holds whatever a date, an abbreviation or a field value filled in.
//! - `formatting_then_parsing_gives_the_number_and_prefix_back` (more than CI can afford, so
//!   compiled only with `--cfg erpcraft_kani_large`): the public `SeriesPattern::format` then
//!   `SeriesPattern::parse_name` on a literal prefix and suffix of up to two characters, a `#`
//!   run of 1 to 3 and a number up to 999. It builds `String`s and runs `write_digits`'s division
//!   loop, which is what kept its first version from finishing in ten minutes; it has not been
//!   run in this form.
//!
//! What no CI harness covers: that `format` lays the prefix, the digits and the suffix end to
//! end (a `clone` and two pushes, read in review and run by the unit tests in `format.rs`), and
//! how the date, abbreviation and field tokens are filled (unit tests in `format.rs` and
//! `date.rs`).
//!
//! Run with `cargo kani -p erpcraft-meta` (Linux, or WSL on Windows), or one at a time:
//!
//! ```sh
//! cargo kani -p erpcraft-meta --harness naming::proofs::text::writing_then_scanning_gives_the_digits_back
//! RUSTFLAGS="--cfg erpcraft_kani_large" cargo kani -p erpcraft-meta \
//!     --harness naming::proofs::name::formatting_then_parsing_gives_the_number_and_prefix_back
//! ```

use super::counter::{
    MAX_COUNTER, MAX_DIGITS, decimal_digits, next_counter, pad_digits, read_digits, scan_digits,
};
use super::format::number_text;

/// The most bytes each of the prefix and the suffix has in the name proofs.
const MAX_AROUND: usize = 2;

/// Any `#` count a parsed pattern can have.
fn any_width() -> u8 {
    let width: u8 = kani::any();
    kani::assume(width >= 1 && usize::from(width) <= MAX_DIGITS);
    width
}

/// The text half: digit values to text and back, with no arithmetic on numbers.
mod text {
    use super::{MAX_DIGITS, any_width, pad_digits, scan_digits};

    // The loops run at most MAX_DIGITS (19) times; one more for each loop's last test, and one
    // to spare.
    #[kani::proof]
    #[kani::unwind(21)]
    fn writing_then_scanning_gives_the_digits_back() {
        let values: [u8; MAX_DIGITS] = kani::any();
        let count: usize = kani::any();
        kani::assume(1 <= count && count <= MAX_DIGITS);
        // What decimal_digits gives: decimal digits, zeros past the count, and no leading zero
        // unless the number is 0 (one digit).
        kani::assume(values.iter().all(|&value| value < 10));
        kani::assume(values[count..].iter().all(|&value| value == 0));
        kani::assume(count == 1 || values[count - 1] != 0);
        let width = any_width();

        let digits = pad_digits(&values[..count], width);
        assert!(digits.as_bytes().len() >= usize::from(width));
        assert!(scan_digits(digits.as_bytes(), width) == Some((values, count)));
    }
}

/// The arithmetic half, and the counter's bounds.
mod arithmetic {
    use super::{MAX_COUNTER, MAX_DIGITS, decimal_digits, next_counter, read_digits};

    /// One byte more than the most digits a counter has, so the too-long path is reached.
    const INPUT: usize = 20;

    /// Taking the last digit off any `u64` and putting it back with checked operations gives the
    /// number again and never fails: one round of `decimal_digits` undone by one round of
    /// `digits_number`, which does exactly `checked_mul(10)` then `checked_add(digit)`.
    #[kani::proof]
    #[kani::solver(kissat)]
    fn a_digit_comes_off_and_goes_back_on() {
        let number: u64 = kani::any();
        let (rest, digit) = (number / 10, number % 10);
        assert!(digit < 10);
        assert!(rest.checked_mul(10).and_then(|tens| tens.checked_add(digit)) == Some(number));
    }

    // Division only, at most MAX_DIGITS (19) rounds; one more for the loop's last test, and one
    // to spare.
    #[kani::proof]
    #[kani::unwind(21)]
    #[kani::solver(kissat)]
    fn decimal_digits_are_digits_without_a_leading_zero() {
        let number: u64 = kani::any();
        kani::assume(number <= MAX_COUNTER);
        let (values, count) = decimal_digits(number);
        assert!(1 <= count && count <= MAX_DIGITS);
        assert!(values.iter().all(|&value| value < 10));
        assert!(values[count..].iter().all(|&value| value == 0));
        assert!(count == 1 || values[count - 1] != 0);
    }

    // The reading loop runs at most INPUT (20) times before the length test stops it; two more.
    #[kani::proof]
    #[kani::unwind(22)]
    #[kani::solver(kissat)]
    fn reading_digits_never_passes_the_counter() {
        let bytes: [u8; INPUT] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= INPUT);
        let width: u8 = kani::any();
        if let Some(number) = read_digits(&bytes[..len], width) {
            assert!(number <= MAX_COUNTER);
        }
    }

    #[kani::proof]
    fn the_counter_step_never_wraps() {
        let current: u64 = kani::any();
        match next_counter(current) {
            Ok(next) => {
                assert!(current < MAX_COUNTER);
                assert!(next == current + 1 && next <= MAX_COUNTER);
            }
            Err(_) => assert!(current >= MAX_COUNTER),
        }
    }
}

/// A whole name: the number found between the prefix and suffix.
mod name {
    use super::{MAX_AROUND, MAX_DIGITS, number_text};

    /// Room for a prefix, a number text and a suffix at their longest.
    const NAME: usize = MAX_AROUND + MAX_DIGITS + MAX_AROUND;

    /// Any bytes, up to `N` of them: the array and how many count.
    fn any_bytes<const N: usize>() -> ([u8; N], usize) {
        let bytes: [u8; N] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= N);
        (bytes, len)
    }

    // The copy runs at most NAME (23) times, and so do the comparisons; one more for the last
    // test, and one to spare.
    #[kani::proof]
    #[kani::unwind(25)]
    fn the_number_text_is_found_between_the_prefix_and_suffix() {
        let (prefix, prefix_len) = any_bytes::<MAX_AROUND>();
        let (number, number_len) = any_bytes::<MAX_DIGITS>();
        let (suffix, suffix_len) = any_bytes::<MAX_AROUND>();
        let (prefix, number, suffix) =
            (&prefix[..prefix_len], &number[..number_len], &suffix[..suffix_len]);

        let mut name = [0u8; NAME];
        let mut len = 0;
        for &byte in prefix.iter().chain(number).chain(suffix) {
            name[len] = byte;
            len += 1;
        }
        assert!(number_text(&name[..len], prefix, suffix) == Ok(number));
    }

    #[cfg(erpcraft_kani_large)]
    use super::super::date::SeriesDate;
    #[cfg(erpcraft_kani_large)]
    use super::super::format::{ParsedName, SeriesContext};
    #[cfg(erpcraft_kani_large)]
    use super::super::pattern::{Part, SeriesPattern, is_literal_char};

    /// The longest `#` run the whole-name proof tries.
    #[cfg(erpcraft_kani_large)]
    const MAX_RUN: u8 = 3;
    /// The largest number it tries: three digits, wider than a run of 1 or 2.
    #[cfg(erpcraft_kani_large)]
    const MAX_NUMBER: u64 = 999;

    /// Any literal of up to [`MAX_AROUND`] characters a literal may hold.
    #[cfg(erpcraft_kani_large)]
    fn any_literal() -> String {
        let (bytes, len) = any_bytes::<MAX_AROUND>();
        let mut text = String::new();
        for &byte in bytes.iter().take(len) {
            kani::assume(is_literal_char(char::from(byte)));
            text.push(char::from(byte));
        }
        text
    }

    // write_digits's loops run at most 19 times; one more for the last test, and one to spare.
    #[cfg(erpcraft_kani_large)]
    #[kani::proof]
    #[kani::unwind(21)]
    fn formatting_then_parsing_gives_the_number_and_prefix_back() {
        let prefix = any_literal();
        let suffix = any_literal();
        let digits: u8 = kani::any();
        kani::assume(digits >= 1 && digits <= MAX_RUN);
        let number: u64 = kani::any();
        kani::assume(number <= MAX_NUMBER);
        let pattern = SeriesPattern::from_parts(
            vec![Part::Literal(prefix.clone())],
            digits,
            vec![Part::Literal(suffix)],
        );
        let date = SeriesDate::new(2026, 12, 10);
        assert!(date.is_ok());
        let Ok(date) = date else { return };
        let context = SeriesContext::on(date);

        let written = pattern.format(&context, number);
        assert!(written.is_ok());
        let Ok(written) = written else { return };
        assert!(written.prefix == prefix);
        let read = pattern.parse_name(&written.name, &context);
        assert!(read == Ok(ParsedName { prefix, number }));
    }
}
