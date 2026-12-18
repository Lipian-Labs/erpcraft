// SPDX-License-Identifier: AGPL-3.0-only
//! Reading `two-factor-sign-in require --tenant <name> --for nobody|administrators|everyone`: whom
//! a tenant requires two-factor sign-in of. The rule is shown by `sign-in-provider show`.

use erpcraft_auth::TwoFactorRule;

use super::{Kind, Spec, TENANT, UsageError, is_help, read_flags};
use crate::cli::command::Command;
use crate::cli::sign_in_command::SignInCommand;

/// The command's first word, as errors name it.
pub(super) const TWO_FACTOR: &str = "two-factor-sign-in";

/// `two-factor-sign-in require`'s option: whom it requires it of.
const FOR: &str = "--for";

/// Reads what follows `two-factor-sign-in`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(TWO_FACTOR))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "require" => parse_require(options),
        _ => Err(UsageError::UnknownSubcommand { command: TWO_FACTOR, takes: "require" }),
    }
}

fn parse_require(options: &[String]) -> Result<Command, UsageError> {
    let command = "two-factor-sign-in require";
    let specs =
        [Spec { name: TENANT, kind: Kind::Single }, Spec { name: FOR, kind: Kind::Single }];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    let typed = flags.required(command, FOR)?;
    let rule = TwoFactorRule::from_name(&typed).ok_or(UsageError::NotTwoFactorRule(FOR))?;
    Ok(Command::SignIn(SignInCommand::RequireTwoFactor { tenant, rule }))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        crate::cli::parse(words.iter().map(OsString::from).collect())
    }

    fn require(rule: TwoFactorRule) -> Result<Command, UsageError> {
        let tenant = "Acme".to_owned();
        Ok(Command::SignIn(SignInCommand::RequireTwoFactor { tenant, rule }))
    }

    #[test]
    fn each_rule_is_read_by_its_name() {
        let words = ["two-factor-sign-in", "require", "--tenant", "Acme", "--for"];
        for rule in TwoFactorRule::ALL {
            let typed = [&words[..], &[rule.as_str()]].concat();
            assert_eq!(read(&typed), require(rule), "{rule:?}");
        }
        let joined = read(&["two-factor-sign-in", "require", "--tenant=Acme", "--for=everyone"]);
        assert_eq!(joined, require(TwoFactorRule::Everyone));
    }

    #[test]
    fn another_word_for_the_rule_is_refused_without_repeating_it() {
        for typed in ["all", "Everyone", "admins", "hunter2-secret"] {
            let rule = format!("--for={typed}");
            let error = read(&["two-factor-sign-in", "require", "--tenant", "Acme", &rule]);
            let error = error.unwrap_err();
            assert_eq!(error, UsageError::NotTwoFactorRule("--for"), "{typed:?}");
            assert_eq!(error.to_string(), "--for takes nobody, administrators or everyone");
        }
    }

    #[test]
    fn the_tenant_and_the_rule_are_both_needed() {
        let no_rule = read(&["two-factor-sign-in", "require", "--tenant", "Acme"]);
        assert!(matches!(no_rule, Err(UsageError::MissingOption { option: FOR, .. })));
        let no_tenant = read(&["two-factor-sign-in", "require", "--for", "everyone"]);
        assert!(matches!(no_tenant, Err(UsageError::MissingOption { option: TENANT, .. })));
    }

    #[test]
    fn a_missing_or_unknown_subcommand_is_refused_and_help_is_given() {
        assert_eq!(read(&[TWO_FACTOR]), Err(UsageError::MissingSubcommand(TWO_FACTOR)));
        assert_eq!(read(&[TWO_FACTOR, "--help"]), Ok(Command::Help));
        assert_eq!(read(&[TWO_FACTOR, "require", "-h"]), Ok(Command::Help));
        let unknown = read(&[TWO_FACTOR, "hunter2-secret"]).unwrap_err();
        assert!(matches!(unknown, UsageError::UnknownSubcommand { .. }), "{unknown:?}");
        assert!(!unknown.to_string().contains("hunter2"));
    }
}
