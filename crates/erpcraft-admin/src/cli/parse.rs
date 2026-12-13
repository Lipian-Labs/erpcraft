// SPDX-License-Identifier: AGPL-3.0-only
//! Reading the command line by hand: five commands and a handful of options do not need a
//! parser crate. Options are `--name value` or `--name=value`. A value is never repeated in an
//! error (an argument typed in the wrong place could be a password); option and command names
//! are.

use std::ffi::OsString;

use thiserror::Error;

use super::command::{Command, DEFAULT_ROLE, NewAdminUser};

/// `migrate`'s one switch.
const STATUS: &str = "--status";
/// `tenant create`'s one option.
const NAME: &str = "--name";
/// `user create`'s options.
const TENANT: &str = "--tenant";
const EMAIL: &str = "--email";
const FULL_NAME: &str = "--full-name";
/// `user create`'s repeatable option.
const ROLE: &str = "--role";
/// Any option starting with this is refused with its own message.
const PASSWORD_PREFIX: &str = "--password";

/// Why the command line could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UsageError {
    /// No command at all.
    #[error("no command given")]
    MissingCommand,
    /// A first word that is no command.
    #[error("unknown command `{0}`")]
    UnknownCommand(String),
    /// `tenant` or `user` without what to do.
    #[error("`{0}` needs a subcommand")]
    MissingSubcommand(&'static str),
    /// `tenant` or `user` followed by a word that is not one of theirs.
    #[error("unknown subcommand `{word}` of `{command}`")]
    UnknownSubcommand {
        /// `tenant` or `user`.
        command: &'static str,
        /// What followed it.
        word: String,
    },
    /// An option the command does not take.
    #[error("`{command}` does not take {option}")]
    UnknownOption {
        /// The command.
        command: &'static str,
        /// The option's name, without any value.
        option: String,
    },
    /// A word that is not an option where only options may be.
    #[error("`{0}` takes only options; a word that is not one was given")]
    UnexpectedArgument(&'static str),
    /// An option without its value.
    #[error("{0} needs a value")]
    MissingValue(&'static str),
    /// A switch given a value.
    #[error("{0} takes no value")]
    SwitchWithValue(&'static str),
    /// A required option not given.
    #[error("`{command}` needs {option}")]
    MissingOption {
        /// The command.
        command: &'static str,
        /// The option.
        option: &'static str,
    },
    /// An option given twice that may be given once.
    #[error("{0} is given more than once")]
    Repeated(&'static str),
    /// An attempt to pass a password as an argument.
    #[error(
        "the password is never taken as an argument: it is asked for at the terminal, or read \
         as one line from standard input"
    )]
    PasswordArgument,
    /// An argument the operating system gave in another encoding.
    #[error("an argument is not valid Unicode")]
    NotUnicode,
}

/// How an option is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Present or not, no value.
    Switch,
    /// One value, at most once.
    Single,
    /// A value, any number of times.
    Repeated,
}

/// An option a command takes.
#[derive(Debug, Clone, Copy)]
struct Spec {
    name: &'static str,
    kind: Kind,
}

/// The options read for one command, by name.
#[derive(Debug, Default)]
struct Flags {
    values: Vec<(&'static str, String)>,
    switches: Vec<&'static str>,
}

impl Flags {
    /// The value of a required single option.
    fn required(
        &mut self,
        command: &'static str,
        option: &'static str,
    ) -> Result<String, UsageError> {
        let found = self.values.iter().position(|(name, _)| *name == option);
        match found {
            Some(at) => Ok(self.values.swap_remove(at).1),
            None => Err(UsageError::MissingOption { command, option }),
        }
    }

    /// Every value of a repeatable option, in the order given.
    fn all(&self, option: &'static str) -> Vec<String> {
        self.values.iter().filter(|(name, _)| *name == option).map(|(_, v)| v.clone()).collect()
    }

    fn switch(&self, option: &'static str) -> bool {
        self.switches.contains(&option)
    }
}

/// Reads the arguments after the program's name.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub fn parse(args: Vec<OsString>) -> Result<Command, UsageError> {
    let words = args
        .into_iter()
        .map(|arg| arg.into_string().map_err(|_| UsageError::NotUnicode))
        .collect::<Result<Vec<String>, UsageError>>()?;
    if words.iter().any(|word| word == "--help" || word == "-h") {
        return Ok(Command::Help);
    }
    let (first, rest) = words.split_first().ok_or(UsageError::MissingCommand)?;
    match first.as_str() {
        "help" => no_options("help", rest).map(|()| Command::Help),
        "--version" | "-V" => no_options("--version", rest).map(|()| Command::Version),
        "migrate" => parse_migrate(rest),
        "tenant" => parse_tenant(rest),
        "user" => parse_user(rest),
        other => Err(UsageError::UnknownCommand(other.to_owned())),
    }
}

fn no_options(command: &'static str, rest: &[String]) -> Result<(), UsageError> {
    read_flags(command, rest, &[]).map(|_| ())
}

fn parse_migrate(rest: &[String]) -> Result<Command, UsageError> {
    let flags = read_flags("migrate", rest, &[Spec { name: STATUS, kind: Kind::Switch }])?;
    Ok(if flags.switch(STATUS) { Command::MigrateStatus } else { Command::Migrate })
}

fn parse_tenant(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand("tenant"))?;
    match sub.as_str() {
        "create" => {
            let command = "tenant create";
            let mut flags =
                read_flags(command, options, &[Spec { name: NAME, kind: Kind::Single }])?;
            Ok(Command::TenantCreate { name: flags.required(command, NAME)? })
        }
        "list" => no_options("tenant list", options).map(|()| Command::TenantList),
        word => Err(UsageError::UnknownSubcommand { command: "tenant", word: word.to_owned() }),
    }
}

fn parse_user(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand("user"))?;
    if sub != "create" {
        return Err(UsageError::UnknownSubcommand { command: "user", word: sub.clone() });
    }
    let command = "user create";
    let specs = [
        Spec { name: TENANT, kind: Kind::Single },
        Spec { name: EMAIL, kind: Kind::Single },
        Spec { name: FULL_NAME, kind: Kind::Single },
        Spec { name: ROLE, kind: Kind::Repeated },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    let mut roles: Vec<String> = Vec::new();
    for role in flags.all(ROLE) {
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    if roles.is_empty() {
        roles.push(DEFAULT_ROLE.to_owned());
    }
    Ok(Command::UserCreate(NewAdminUser {
        tenant: flags.required(command, TENANT)?,
        email: flags.required(command, EMAIL)?,
        full_name: flags.required(command, FULL_NAME)?,
        roles,
    }))
}

/// Reads `words` as options of `command`, each one of `specs`.
fn read_flags(
    command: &'static str,
    words: &[String],
    specs: &[Spec],
) -> Result<Flags, UsageError> {
    let mut flags = Flags::default();
    let mut words = words.iter().peekable();
    while let Some(word) = words.next() {
        let (name, inline) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (word.as_str(), None),
        };
        let spec = find_spec(command, name, specs)?;
        if spec.kind == Kind::Switch {
            if inline.is_some() {
                return Err(UsageError::SwitchWithValue(spec.name));
            }
            flags.switches.push(spec.name);
            continue;
        }
        if spec.kind == Kind::Single && flags.values.iter().any(|(name, _)| *name == spec.name) {
            return Err(UsageError::Repeated(spec.name));
        }
        // The next word is the value unless it is an option itself: a value starting with `--`
        // is given as `--option=value`.
        let value = match inline {
            Some(value) => Some(value),
            None => words.next_if(|next| !next.starts_with("--")).cloned(),
        };
        flags.values.push((spec.name, value.ok_or(UsageError::MissingValue(spec.name))?));
    }
    Ok(flags)
}

/// The spec of option `name` among `specs`.
fn find_spec(command: &'static str, name: &str, specs: &[Spec]) -> Result<Spec, UsageError> {
    if !name.starts_with("--") {
        return Err(UsageError::UnexpectedArgument(command));
    }
    if name.starts_with(PASSWORD_PREFIX) {
        return Err(UsageError::PasswordArgument);
    }
    specs
        .iter()
        .find(|spec| spec.name == name)
        .copied()
        .ok_or_else(|| UsageError::UnknownOption { command, option: name.to_owned() })
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
