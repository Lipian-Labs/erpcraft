// SPDX-License-Identifier: AGPL-3.0-only
//! Kani proofs for money as text (`docs/plan.md`, "Bounded checking and property tests").
//!
//! # Writing an amount and reading it back gives the same amount
//!
//! Writing is [`digits`] (the amount's decimal digits) then [`write_digits`] (the text);
//! reading is [`Reading::scan`] (the text's digits, packed) then `number` (their amount). A
//! solver given all four at once does not finish: `reports/kani-money-proofs.qmd` has the
//! measurements. So the text and the arithmetic are proven apart:
//!
//! 1. **Text**, `writing_digits_then_scanning_gives_them_back`, once for each built-in format:
//!    any decimal digits up to `AMOUNT_DIGITS` of them, written in that format with either sign
//!    at any ISO scale and scanned, come back as the same digits and sign. No arithmetic is
//!    involved. CI runs it for the plain format only: see "Proofs that need more memory".
//! 2. **Arithmetic**, in [`arithmetic`]: the digits of any amount are decimal digits padded with
//!    zeros; an amount the kernel allows has at most `AMOUNT_DIGITS` of them, so step 1 covers
//!    it; and taking a digit off a number (`/ 10`, `% 10`, what [`digits`] does) is undone by
//!    putting it back (`* 10 +`, what `number` does).
//!
//! Kani does not check the induction over the digits that joins the halves: `number` puts
//! back, most significant first, exactly the digits that [`digits`] took off, least significant
//! first, so by the last arithmetic harness it ends at the amount it started from. The unit
//! tests in `mod.rs` run the whole round trip in every format, at every scale and with both
//! signs, on amounts around every power of ten.
//!
//! # Proofs that need more memory
//!
//! The text proof's cost grows much faster than the text: the scanner decides how far to step
//! from the byte it reads, so with unknown digits every later byte may be a digit or part of a
//! separator. Each format's loops are therefore unrolled only as far as its own longest text
//! needs (the numbers at the end of this file), and that decides what it costs (Kani 0.68.0 in WSL with 31 GB;
//! `reports/kani-money-proofs.qmd` and issue #84 have the measurements):
//!
//! | Format | Longest text | Peak memory | Time |
//! |---|---|---|---|
//! | `plain` | 27 bytes | 4.3 GB | 5 min |
//! | `en_us`, `de_de` | 35 bytes | 9.5 GB | 13 min |
//! | `en_in` | 38 bytes | 10.7 GB | 16 min |
//! | `fr_ca` | 43 bytes | 22.9 GB | 37 min |
//! | `fr_fr`, `de_ch` | 51 bytes | not run: more than 31 GB, by the growth above | |
//!
//! CI's runners have the memory for `plain` alone (the `en_us` proof was stopped there part
//! way, for memory), so the other six text proofs are compiled only with
//! `--cfg erpcraft_kani_large` and CI leaves them out. `en_us`, `de_de`, `en_in` and `fr_ca`
//! have each passed once, on the machine above. **`fr_fr` and `de_ch` have never been run**:
//! they are written and waiting for a machine with more memory (64 GB or more is the guess).
//! `.github/workflows/large-proofs.yml` runs all of these on larger runners, monthly and on demand
//! (`docs/ci.md`).
//! Until a runner can hold them, the six formats' round trip rests in CI on the unit tests. To
//! run one where there is room:
//!
//! ```sh
//! RUSTFLAGS="--cfg erpcraft_kani_large" cargo kani -p erpcraft-core \
//!     --harness money::proofs::fr_fr::writing_digits_then_scanning_gives_them_back
//! ```
//!
//! Run them one at a time: a machine that runs out of memory part way stops answering.
//!
//! # Reading never panics or overflows
//!
//! `reading_never_panics_or_overflows`, once for each built-in format (CI runs five of the
//! seven: `fr_fr`'s and `fr_ca`'s pass in 9.5 and 9.3 GB but the runner has stopped each for
//! memory, so they are gated like the text proofs above until a runner can hold them): any byte string up to
//! [`INPUT`] bytes long gives an amount or an error.
//!
//! Each format has its own harness so the solver follows constant separators, and so CI can
//! run the formats side by side (the `kani` job in `.github/workflows/ci.yml` names the modules
//! here). Run them all with `cargo kani -p erpcraft-core` (Linux, or WSL on Windows): about
//! 11 GB at the most, one harness at a time.

use super::number_format::NumberFormat;
use super::parse::{AMOUNT_DIGITS, Reading, pack, parse_bytes};
use super::write::{Text, write_digits};
use super::{MAX_SCALE, Scale};

/// The longest input the no-panic proof covers: past [`AMOUNT_DIGITS`], so the too-large path is
/// reached.
const INPUT: usize = 28;

/// Any ISO 4217 scale.
fn any_scale() -> Scale {
    let places: u8 = kani::any();
    kani::assume(places <= MAX_SCALE);
    Scale(places)
}

/// The arithmetic half of the round trip: what [`digits`](super::write::digits) gives.
mod arithmetic {
    use erpcraft_ledger_kernel::MAX_AMOUNT;

    use super::super::MAX_SCALE;
    use super::super::parse::AMOUNT_DIGITS;
    use super::super::write::{MAX_DIGITS, digits};

    /// Any number of digits `write_amount` asks for at least: one more than an ISO scale.
    fn any_minimum() -> usize {
        let min: usize = kani::any();
        kani::assume(1 <= min && min <= usize::from(MAX_SCALE) + 1);
        min
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    fn a_digit_comes_off_and_goes_back_on() {
        let magnitude: u128 = kani::any();
        let (rest, digit) = (magnitude / 10, magnitude % 10);
        assert!(digit < 10 && rest <= u128::MAX / 10 && rest * 10 + digit == magnitude);
    }

    #[kani::proof]
    #[kani::unwind(41)]
    #[kani::solver(kissat)]
    fn digits_are_decimal_and_padded() {
        let min = any_minimum();
        let (digits, count) = digits(kani::any(), min);
        assert!(min <= count && count <= MAX_DIGITS);
        assert!(digits.iter().all(|&digit| digit < 10));
        assert!(digits[count..].iter().all(|&digit| digit == 0));
    }

    #[kani::proof]
    #[kani::unwind(41)]
    #[kani::solver(kissat)]
    fn an_amount_the_kernel_allows_has_amount_digits_digits() {
        let magnitude: u128 = kani::any();
        kani::assume(magnitude <= MAX_AMOUNT.unsigned_abs());
        assert!(digits(magnitude, any_minimum()).1 <= AMOUNT_DIGITS);
    }
}

/// Any [`AMOUNT_DIGITS`] decimal digits or fewer, written in `format` with either sign at any
/// ISO scale and scanned, come back as they were.
fn round_trip(format: &NumberFormat) {
    let scale = any_scale();
    let digits: [u8; AMOUNT_DIGITS] = kani::any();
    let count: usize = kani::any();
    kani::assume(usize::from(scale.places()) < count && count <= AMOUNT_DIGITS);
    kani::assume(digits.iter().all(|&digit| digit < 10));
    kani::assume(digits[count..].iter().all(|&digit| digit == 0));
    let negative: bool = kani::any();
    let mut text = Text::new();
    write_digits(negative, &digits[..count], scale, format, &mut text);
    let mut reading = Reading::new(scale, format);
    assert_eq!(reading.scan(text.as_bytes()), Ok(negative));
    assert!(reading.digits == pack(&digits));
}

/// Reading any bytes up to [`INPUT`] long in `format` returns: no panic, no overflow.
fn read_anything(format: &NumberFormat) {
    let bytes: [u8; INPUT] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= INPUT);
    let _ = parse_bytes(&bytes[..len], any_scale(), format);
}

/// Both proofs for each built-in format, in a module named after it (CI's `kani` job runs one
/// module on each runner). An entry gives the format, how often its text proof's loops are
/// unrolled, and for a text proof that needs more memory than CI has, the `cfg` it is compiled
/// under (see "Proofs that need more memory" in the module's documentation).
///
/// The loops are unrolled once for each byte of the format's longest text and twice more (the
/// loop's last test, and the write before it). The longest text is a sign, [`AMOUNT_DIGITS`]
/// digits, a decimal separator and the group separators at scale 0: 8 in thousands, 11 in the
/// Indian grouping. Kani takes only a plain number here, so the sums are in the comments.
macro_rules! proofs_for {
    ($($module:ident: $format:expr, $unwind:literal $(, $gate:meta $(, reading $reading_gate:meta)?)?;)*) => {
        $(
            mod $module {
                // Unused in a module whose proofs are both left out of this build.
                #[allow(unused_imports)]
                use super::{NumberFormat, read_anything};

                $(#[$gate])?
                #[kani::proof]
                #[kani::unwind($unwind)]
                #[kani::solver(kissat)]
                fn writing_digits_then_scanning_gives_them_back() {
                    super::round_trip(&$format);
                }

                $($(#[$reading_gate])?)?
                #[kani::proof]
                #[kani::unwind(30)]
                #[kani::solver(kissat)]
                fn reading_never_panics_or_overflows() {
                    read_anything(&$format);
                }
            }
        )*

        /// Fails the build when a format joins [`NumberFormat::ALL`] without its proofs.
        const _: () = assert!(NumberFormat::ALL.len() == [$(stringify!($module)),*].len());
    };
}

proofs_for! {
    // 27 bytes: no group separators. The one text proof CI runs (4.3 GB).
    plain: NumberFormat::PLAIN, 29;
    // 35 bytes: 8 separators of one byte. They pass in 9.5 GB; CI's runner was stopped for
    // memory part way through en_us.
    en_us: NumberFormat::EN_US, 37, cfg(erpcraft_kani_large);
    de_de: NumberFormat::DE_DE, 37, cfg(erpcraft_kani_large);
    // 38 bytes: 11 separators of one byte. Passes in 10.7 GB.
    en_in: NumberFormat::EN_IN, 40, cfg(erpcraft_kani_large);
    // 43 bytes: 8 separators of two bytes. Passed once in 22.9 GB.
    // Its reading proof is gated too (9.3 GB): CI's runner has passed it and has been stopped
    // for memory on it.
    fr_ca: NumberFormat::FR_CA, 45, cfg(erpcraft_kani_large), reading cfg(erpcraft_kani_large);
    // 51 bytes: 8 separators of three bytes. Never run: they need more memory than any machine
    // we have tried. Run them, and take the gate off any that CI can hold, when a machine with
    // the memory is to hand.
    // fr_fr's reading proof is gated too: it passed once on CI's runner and was stopped for
    // memory twice afterwards.
    fr_fr: NumberFormat::FR_FR, 53, cfg(erpcraft_kani_large), reading cfg(erpcraft_kani_large);
    de_ch: NumberFormat::DE_CH, 53, cfg(erpcraft_kani_large);
}
