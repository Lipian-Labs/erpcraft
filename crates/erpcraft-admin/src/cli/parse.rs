// SPDX-License-Identifier: AGPL-3.0-only
//! Reading the command line by hand: some twenty commands and a handful of options do not need a
//! parser crate. `agent-key`'s are read in `parse/agent_key.rs`, `series`'s in `parse/series.rs`,
//! and those about how a tenant's users sign in in `parse/sign_in.rs`, `parse/directory.rs` and
//! `parse/two_factor.rs`. Options are `--name value` or `--name=value`. An error repeats only the
//! names of known commands and options, never a word that was typed (a word in the wrong place
//! could be a password). Help is `-h` or `--help` where a command, subcommand or option is
//! expected; as an option's value it is just the value.

use std::ffi::OsString;

use thiserror::Error;

use super::command::{Command, DEFAULT_ROLE, NewAdminUser, UserRef};
use crate::migrate::LockWait;

mod agent_key;
mod directory;
mod series;
mod sign_in;
mod two_factor;

/// `migrate`'s switch.
const STATUS: &str = "--status";
/// `migrate`'s option: how many seconds to wait for another run's lock.
const LOCK_TIMEOUT: &str = "--lock-timeout";
/// What `migrate --status` is called in an error: it takes no option of its own.
const MIGRATE_STATUS: &str = "migrate --status";
/// `tenant create`'s one option.
const NAME: &str = "--name";
/// The options every `user` command names its user by; the other commands use them too.
const TENANT: &str = "--tenant";
const EMAIL: &str = "--email";
/// `user create`'s option.
const FULL_NAME: &str = "--full-name";
/// `user create`'s repeatable option.
const ROLE: &str = "--role";
/// Any word starting with this is refused with its own message, wherever it is.
const PASSWORD_PREFIX: &str = "--password";
/// The words that ask for help.
const HELP: [&str; 2] = ["-h", "--help"];
/// What the errors list as the commands and subcommands.
const COMMANDS: &str = "migrate, tenant, user, agent-key, sign-in-provider, sign-in-directory, \
                        password-sign-in, local-admin, sign-in-link, two-factor-sign-in, series, \
                        help, --version";
const TENANT_SUBCOMMANDS: &str = "create, list";
/// What an error says a command with no options takes.
const NO_OPTIONS: &str = "no options";
const USER_SUBCOMMANDS: &str = "create, disable, enable, reset-password, reset-two-factor";

/// Why the command line could not be read. No variant holds a word that was typed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UsageError {
    /// No command at all.
    #[error("no command given")]
    MissingCommand,
    /// A first word that is no command.
    #[error("unknown command; the commands are {commands}", commands = COMMANDS)]
    UnknownCommand,
    /// A command that takes a subcommand, such as `tenant`, without one.
    #[error("`{0}` needs a subcommand")]
    MissingSubcommand(&'static str),
    /// Such a command followed by a word that is not one of its subcommands.
    #[error("unknown subcommand of `{command}`; it takes {takes}")]
    UnknownSubcommand {
        /// The command.
        command: &'static str,
        /// Its subcommands.
        takes: &'static str,
    },
    /// An option the command does not take.
    #[error("`{command}` does not take that option; it takes {takes}")]
    UnknownOption {
        /// The command.
        command: &'static str,
        /// The options it takes, by name, or "no options".
        takes: String,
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
    /// An option that takes seconds, given something else.
    #[error("{0} takes a whole number of seconds, from 0 to 2147483")]
    NotSeconds(&'static str),
    /// An option that takes an id, given something else.
    #[error("{0} takes an id: a whole number above 0")]
    NotAnId(&'static str),
    /// An option that takes a series' next number, given something else.
    #[error("{0} takes the next number: a whole number from 1 to 9223372036854775807")]
    NotNextNumber(&'static str),
    /// An option that takes days, given something else.
    #[error("{0} takes a whole number of days, from 1 to 90")]
    NotDays(&'static str),
    /// An option that takes a directory's kind, given something else.
    #[error("{0} takes active-directory, openldap, freeipa or 389ds")]
    NotDirectoryKind(&'static str),
    /// An option that takes whom two-factor sign-in is required of, given something else.
    #[error("{0} takes nobody, administrators or everyone")]
    NotTwoFactorRule(&'static str),
    /// An option that only goes with another one.
    #[error("{option} needs {with}")]
    OnlyWith {
        /// The option given.
        option: &'static str,
        /// The one it goes with.
        with: &'static str,
    },
    /// None, or both, of two options of which the command needs one.
    #[error("`{command}` needs either {options}")]
    OneOf {
        /// The command.
        command: &'static str,
        /// The two options.
        options: &'static str,
    },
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

/// The options read for one command, by name, or a request for help.
#[derive(Debug, Default)]
struct Flags {
    help: bool,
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
        self.optional(option).ok_or(UsageError::MissingOption { command, option })
    }

    /// The value of a single option, if it was given.
    fn optional(&mut self, option: &'static str) -> Option<String> {
        let at = self.values.iter().position(|(name, _)| *name == option)?;
        Some(self.values.swap_remove(at).1)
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
    if words.iter().any(|word| option_name(word).starts_with(PASSWORD_PREFIX)) {
        return Err(UsageError::PasswordArgument);
    }
    let (first, rest) = words.split_first().ok_or(UsageError::MissingCommand)?;
    match first.as_str() {
        word if word == "help" || is_help(word) => Ok(Command::Help),
        "--version" | "-V" => Ok(no_options("--version", rest)?.unwrap_or(Command::Version)),
        "migrate" => parse_migrate(rest),
        "tenant" => parse_tenant(rest),
        "user" => parse_user(rest),
        "agent-key" => agent_key::parse(rest),
        sign_in::PROVIDER => sign_in::parse_provider(rest),
        directory::DIRECTORY => directory::parse(rest),
        sign_in::PASSWORDS => sign_in::parse_passwords(rest),
        sign_in::LOCAL_ADMIN => sign_in::parse_local_admin(rest),
        sign_in::LINK => sign_in::parse_link(rest),
        two_factor::TWO_FACTOR => two_factor::parse(rest),
        series::SERIES => series::parse(rest),
        _ => Err(UsageError::UnknownCommand),
    }
}

/// `true` for a word that asks for help.
fn is_help(word: &str) -> bool {
    HELP.contains(&word)
}

/// The name part of an option word (before any `=`), or the whole word.
fn option_name(word: &str) -> &str {
    word.split_once('=').map_or(word, |(name, _)| name)
}

/// Checks that `command` was given no options: `Some(Help)` if it was asked for help.
fn no_options(command: &'static str, rest: &[String]) -> Result<Option<Command>, UsageError> {
    let flags = read_flags(command, rest, &[])?;
    Ok(flags.help.then_some(Command::Help))
}

fn parse_migrate(rest: &[String]) -> Result<Command, UsageError> {
    let specs = [
        Spec { name: STATUS, kind: Kind::Switch },
        Spec { name: LOCK_TIMEOUT, kind: Kind::Single },
    ];
    let mut flags = read_flags("migrate", rest, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let typed = flags.optional(LOCK_TIMEOUT);
    if flags.switch(STATUS) {
        // The status takes no lock, so a wait for one means nothing there.
        return match typed {
            None => Ok(Command::MigrateStatus),
            Some(_) => Err(UsageError::UnknownOption {
                command: MIGRATE_STATUS,
                takes: NO_OPTIONS.to_owned(),
            }),
        };
    }
    let lock_wait = match typed {
        Some(seconds) => {
            let seconds: Option<u32> = seconds.parse().ok();
            seconds.and_then(LockWait::within_limit).ok_or(UsageError::NotSeconds(LOCK_TIMEOUT))?
        }
        None => LockWait::default(),
    };
    Ok(Command::Migrate { lock_wait })
}

fn parse_tenant(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand("tenant"))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "create" => {
            let command = "tenant create";
            let mut flags =
                read_flags(command, options, &[Spec { name: NAME, kind: Kind::Single }])?;
            if flags.help {
                return Ok(Command::Help);
            }
            Ok(Command::TenantCreate { name: flags.required(command, NAME)? })
        }
        "list" => Ok(no_options("tenant list", options)?.unwrap_or(Command::TenantList)),
        _ => Err(UsageError::UnknownSubcommand { command: "tenant", takes: TENANT_SUBCOMMANDS }),
    }
}

fn parse_user(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand("user"))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "create" => parse_user_create(options),
        "disable" => parse_user_ref("user disable", options, Command::UserDisable),
        "enable" => parse_user_ref("user enable", options, Command::UserEnable),
        "reset-password" => {
            parse_user_ref("user reset-password", options, Command::UserResetPassword)
        }
        "reset-two-factor" => {
            parse_user_ref("user reset-two-factor", options, Command::UserResetTwoFactor)
        }
        _ => Err(UsageError::UnknownSubcommand { command: "user", takes: USER_SUBCOMMANDS }),
    }
}

/// A command on an existing user: `--tenant` and `--email`, both required, made by `make`.
fn parse_user_ref(
    command: &'static str,
    options: &[String],
    make: fn(UserRef) -> Command,
) -> Result<Command, UsageError> {
    let specs =
        [Spec { name: TENANT, kind: Kind::Single }, Spec { name: EMAIL, kind: Kind::Single }];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    Ok(make(UserRef {
        tenant: flags.required(command, TENANT)?,
        email: flags.required(command, EMAIL)?,
    }))
}

fn parse_user_create(options: &[String]) -> Result<Command, UsageError> {
    let command = "user create";
    let specs = [
        Spec { name: TENANT, kind: Kind::Single },
        Spec { name: EMAIL, kind: Kind::Single },
        Spec { name: FULL_NAME, kind: Kind::Single },
        Spec { name: ROLE, kind: Kind::Repeated },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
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

/// Reads `words` as options of `command`, each one of `specs`; stops at a request for help.
fn read_flags(
    command: &'static str,
    words: &[String],
    specs: &[Spec],
) -> Result<Flags, UsageError> {
    let mut flags = Flags::default();
    let mut words = words.iter().peekable();
    while let Some(word) = words.next() {
        if is_help(word) {
            flags.help = true;
            return Ok(flags);
        }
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
        // is given as `--option=value`. `-h` there is a value, not a request for help.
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
    specs.iter().find(|spec| spec.name == name).copied().ok_or_else(|| {
        let names: Vec<&str> = specs.iter().map(|spec| spec.name).collect();
        let takes = if names.is_empty() { NO_OPTIONS.to_owned() } else { names.join(", ") };
        UsageError::UnknownOption { command, takes }
    })
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
