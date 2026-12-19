// SPDX-License-Identifier: AGPL-3.0-only
//! Reading `series list` and `series set`.

use super::{Kind, Spec, TENANT, UsageError, is_help, read_flags};
use crate::cli::command::Command;
use crate::cli::series_command::{SeriesCommand, SeriesSetRequest};
use crate::series::NextNumber;

/// The command's first word.
pub(super) const SERIES: &str = "series";
/// `series set`'s options.
const PREFIX: &str = "--prefix";
const PATTERN: &str = "--series";
const NEXT: &str = "--next";
/// What an error lists as the subcommands.
const SUBCOMMANDS: &str = "list, set";

/// Reads what follows `series`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(SERIES))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "list" => parse_list(options),
        "set" => parse_set(options),
        _ => Err(UsageError::UnknownSubcommand { command: SERIES, takes: SUBCOMMANDS }),
    }
}

fn parse_list(options: &[String]) -> Result<Command, UsageError> {
    let command = "series list";
    let mut flags = read_flags(command, options, &[Spec { name: TENANT, kind: Kind::Single }])?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    Ok(Command::Series(SeriesCommand::List { tenant }))
}

fn parse_set(options: &[String]) -> Result<Command, UsageError> {
    let command = "series set";
    let specs = [
        Spec { name: TENANT, kind: Kind::Single },
        Spec { name: PREFIX, kind: Kind::Single },
        Spec { name: PATTERN, kind: Kind::Single },
        Spec { name: NEXT, kind: Kind::Single },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    let prefix = flags.required(command, PREFIX)?;
    let series = flags.optional(PATTERN);
    let next = next_number(&flags.required(command, NEXT)?)?;
    Ok(Command::Series(SeriesCommand::Set(SeriesSetRequest { tenant, prefix, series, next })))
}

/// `typed` as the next number: digits only, from 1 to the largest a counter holds.
fn next_number(typed: &str) -> Result<NextNumber, UsageError> {
    let digits_only = !typed.is_empty() && typed.bytes().all(|byte| byte.is_ascii_digit());
    let number = if digits_only { typed.parse::<i64>().ok() } else { None };
    number.and_then(NextNumber::new).ok_or(UsageError::NotNextNumber(NEXT))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        crate::cli::parse(words.iter().map(OsString::from).collect())
    }

    /// `series set` on Acme's `SINV-2026-`, with the pattern if given, for next number `next`.
    fn set(series: Option<&str>, next: i64) -> Command {
        let next = NextNumber::new(next).expect("a next number");
        let request = SeriesSetRequest {
            tenant: "Acme".to_owned(),
            prefix: "SINV-2026-".to_owned(),
            series: series.map(str::to_owned),
            next,
        };
        Command::Series(SeriesCommand::Set(request))
    }

    #[test]
    fn the_counters_of_a_tenant_are_listed() {
        let list = SeriesCommand::List { tenant: "Acme".to_owned() };
        assert_eq!(read(&["series", "list", "--tenant", "Acme"]), Ok(Command::Series(list)));
    }

    #[test]
    fn a_counter_is_set_by_its_prefix_and_if_need_be_its_pattern() {
        let words = ["series", "set", "--tenant", "Acme", "--prefix", "SINV-2026-", "--next=42"];
        assert_eq!(read(&words), Ok(set(None, 42)));
        let words = [
            "series",
            "set",
            "--next=1000",
            "--series",
            "SINV-.YYYY.-.#####",
            "--prefix=SINV-2026-",
            "--tenant",
            "Acme",
        ];
        assert_eq!(read(&words), Ok(set(Some("SINV-.YYYY.-.#####"), 1_000)));
    }

    #[test]
    fn an_empty_prefix_is_a_prefix() {
        let words = ["series", "set", "--tenant", "Acme", "--prefix", "", "--next", "7"];
        let Ok(Command::Series(SeriesCommand::Set(request))) = read(&words) else {
            panic!("an empty prefix is read");
        };
        assert_eq!(request.prefix, "");
    }

    #[test]
    fn the_largest_next_number_is_what_a_counter_holds() {
        let largest = "--next=9223372036854775807";
        let words = ["series", "set", "--tenant", "Acme", "--prefix", "SINV-2026-", largest];
        assert_eq!(read(&words), Ok(set(None, i64::MAX)));
    }

    #[test]
    fn a_next_number_that_is_not_one_is_refused_without_repeating_it() {
        for typed in ["", "0", "-3", "+5", "1.5", "1e3", " 7", "9223372036854775808", "secret"] {
            let option = format!("--next={typed}");
            let words = ["series", "set", "--tenant", "Acme", "--prefix", "SINV-", &option];
            let error = read(&words).unwrap_err();
            assert_eq!(error, UsageError::NotNextNumber("--next"), "{typed:?}");
            assert_eq!(
                error.to_string(),
                "--next takes the next number: a whole number from 1 to 9223372036854775807"
            );
        }
    }

    #[test]
    fn a_required_option_left_out_is_named() {
        for (words, command, option) in [
            (&["series", "list"][..], "series list", "--tenant"),
            (&["series", "set", "--prefix", "S-", "--next", "2"], "series set", "--tenant"),
            (&["series", "set", "--tenant", "Acme", "--next", "2"], "series set", "--prefix"),
            (&["series", "set", "--tenant", "Acme", "--prefix", "S-"], "series set", "--next"),
        ] {
            assert_eq!(read(words), Err(UsageError::MissingOption { command, option }));
        }
    }

    #[test]
    fn a_missing_or_unknown_subcommand_is_refused_and_help_is_given() {
        assert_eq!(read(&["series"]), Err(UsageError::MissingSubcommand("series")));
        let unknown = UsageError::UnknownSubcommand { command: "series", takes: "list, set" };
        assert_eq!(read(&["series", "reset"]), Err(unknown));
        for words in [
            &["series", "--help"][..],
            &["series", "list", "-h"],
            &["series", "set", "--tenant", "Acme", "--help"],
        ] {
            assert_eq!(read(words), Ok(Command::Help), "{words:?}");
        }
    }
}
