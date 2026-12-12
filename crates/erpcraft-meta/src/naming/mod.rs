// SPDX-License-Identifier: AGPL-3.0-only
//! Numbering series (#63): record names such as `SINV-2026-00042`.
//!
//! - [`SeriesPattern::parse`] reads a pattern as ERPNext writes it (`SINV-.YYYY.-.#####`) into
//!   typed parts, refusing a bad one with a [`PatternError`]. [`crate::Schema::new`] runs it on
//!   every [`crate::NamingRule::Series`], and checks with [`SeriesPattern::check_name_length`]
//!   that no name it writes can pass the 140-character name column.
//! - [`SeriesPattern::prefix`] fills in the part before the number: the counter is kept per
//!   tenant, pattern and prefix, so a pattern with `YYYY` counts from 1 again each year.
//!   [`SeriesPattern::format`] writes the whole name for a number, and
//!   [`SeriesPattern::parse_name`] reads a name back into its prefix and number.
//! - The counter is a `u64` up to [`MAX_COUNTER`] (`i64::MAX`, what the database's `BIGINT`
//!   holds). [`next_counter`] never wraps; a number wider than the `#` run is written in full.
//!
//! Series are gap-free: the database takes the next number in the transaction that inserts the
//! record, under a row lock on the counter, so a transaction that rolls back gives its number
//! back (`erpcraft-db/migrations/20261213090000_numbering_series.sql`; `docs/plan.md`, "The
//! database as the last line").
//!
//! Pure code: no I/O, no clock (the caller gives the date), no panics. Kani proofs in
//! `proofs.rs` show, in a text half and an arithmetic half joined by hand, that writing a number
//! and reading it back gives the same number, that the number is found exactly between the
//! prefix and suffix, and that the counter cannot overflow silently.

mod check;
mod counter;
mod date;
mod error;
mod format;
mod pattern;
#[cfg(kani)]
mod proofs;

pub(crate) use check::check_series;
pub use counter::{MAX_COUNTER, MAX_DIGITS, next_counter};
pub use date::SeriesDate;
pub use error::{NameError, PatternError};
pub use format::{ParsedName, SeriesContext, SeriesName};
pub use pattern::{
    ABBR_FIELD_LENGTH, DATE_TEXT_LENGTH, DateToken, INT_TEXT_LENGTH, MAX_ABBR_LENGTH,
    MAX_NAME_LENGTH, MAX_PATTERN_LENGTH, Part, SeriesPattern,
};
