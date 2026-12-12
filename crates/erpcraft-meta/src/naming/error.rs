// SPDX-License-Identifier: AGPL-3.0-only
//! Why a series pattern was refused, and why a name could not be written or read with one.

use thiserror::Error;

/// Why a numbering series pattern was refused when its record type was defined.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PatternError {
    /// The pattern holds nothing.
    #[error("the pattern is empty")]
    Empty,

    /// The pattern text is longer than any pattern needs.
    #[error("the pattern is longer than {limit} bytes")]
    TooLong {
        /// The most bytes a pattern may have.
        limit: usize,
    },

    /// No part is a run of `#`, so there is nowhere to put the number.
    #[error("no part is a run of `#` for the number: end the pattern with `.#####`, say")]
    NoCounter,

    /// Two parts are runs of `#`; a series has one number.
    #[error("two parts are runs of `#`: a series has one number")]
    TwoCounters,

    /// The run of `#` asks for more digits than the counter can ever have.
    #[error("the number has {digits} `#`, more than the {limit} digits a counter can have")]
    TooManyDigits {
        /// The `#` in the run.
        digits: usize,
        /// The most digits a counter has.
        limit: usize,
    },

    /// A `#` stands inside other text instead of in a part of its own.
    #[error("part {part:?} mixes `#` with other text: put the `#` run in a part of its own")]
    MisplacedHash {
        /// The part as written.
        part: String,
    },

    /// A literal part holds a character a name may not.
    #[error("part {part:?} holds a character outside A-Z, 0-9 and `-`")]
    InvalidCharacter {
        /// The part as written.
        part: String,
    },

    /// A part with braces is not `{field}` with a safe field name.
    #[error("part {part:?} is not a field token: write `{{field_name}}`, the whole part")]
    InvalidField {
        /// The part as written.
        part: String,
    },

    /// A token ERPNext knows that ERPCraft cannot fill yet.
    #[error("token {part:?} is not supported yet")]
    UnsupportedToken {
        /// The token as written.
        part: String,
    },

    /// A field token names a field the record type does not have.
    #[error("field token `{{{field}}}` names no field of the record type")]
    UnknownField {
        /// The field named.
        field: String,
    },

    /// A field token names a field whose value cannot go into a name.
    #[error(
        "field `{field}` cannot go into a name: use a data, select, int or date field \
         (a link's name or a text can be too long)"
    )]
    UnusableField {
        /// The field named.
        field: String,
    },

    /// A value of variable width (a field's, or the company abbreviation) is on a side of the
    /// number where digits can run into it, so once a number outgrows its digits two names could
    /// be one (`A1` then `001`, and `A` then `1001`).
    #[error(
        "`{token}` has no fixed width, so the text against the number on its side must not be \
         a digit: put `-` there, so two records cannot get the same name"
    )]
    VariableNextToCounter {
        /// The token, as the pattern writes it.
        token: String,
    },

    /// A field token names a personal or sensitive field. A record's name is shown wherever the
    /// record is linked and kept in the audit log in full, so the field's value would be too.
    #[error("field `{field}` is personal or sensitive, so its value cannot go into a name")]
    PrivateField {
        /// The field named.
        field: String,
    },

    /// With every value at its longest and the number at its digit count, a name would not fit
    /// the name column.
    #[error("a name could be {length} characters long, more than the {limit} a name may have")]
    NameTooLong {
        /// The longest name the pattern can write.
        length: usize,
        /// The length of the name column.
        limit: usize,
    },
}

/// Why a name could not be written with a series, or read back from one.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NameError {
    /// The date given is not a calendar date from year 1 to 9999.
    #[error("{year:04}-{month:02}-{day:02} is not a date from year 1 to 9999")]
    InvalidDate {
        /// The year given.
        year: u16,
        /// The month given.
        month: u8,
        /// The day given.
        day: u8,
    },

    /// The pattern takes a field the context does not give.
    #[error("the series needs field `{field}`, which has no value")]
    MissingField {
        /// The field.
        field: String,
    },

    /// The pattern takes the company abbreviation and the context gives none.
    #[error("the series needs the company abbreviation, and none was given")]
    MissingAbbr,

    /// The company abbreviation is longer than a series allows.
    #[error("the company abbreviation is longer than the {limit} characters a series allows")]
    AbbrTooLong {
        /// The most characters an abbreviation may have in a name.
        limit: usize,
    },

    /// A value given for a token holds a control character.
    #[error("the value for `{token}` holds a control character")]
    InvalidValue {
        /// The token (`ABBR` or the field name).
        token: String,
    },

    /// The name, or the prefix alone, would not fit the name column.
    #[error("the name would be {length} characters long, more than the {limit} a name may have")]
    NameTooLong {
        /// Its length in characters.
        length: usize,
        /// The length of the name column.
        limit: usize,
    },

    /// A number past what the counter column holds.
    #[error("number {number} is past the largest a counter holds")]
    CounterOutOfRange {
        /// The number given.
        number: u64,
    },

    /// The counter is at its largest, so there is no next number.
    #[error("the counter is at {current} and has no next number")]
    CounterExhausted {
        /// The counter's value.
        current: u64,
    },

    /// The name does not start with the series' prefix for this context.
    #[error("the name does not start with the series' prefix")]
    PrefixMismatch,

    /// The name does not end with the series' text after the number for this context.
    #[error("the name does not end with the series' text after the number")]
    SuffixMismatch,

    /// Where the number goes, the name holds something this series never writes.
    #[error("the name holds no number this series writes where the number goes")]
    NumberMismatch,
}
