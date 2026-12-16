// SPDX-License-Identifier: AGPL-3.0-only
//! Reading `sign-in-provider`, `password-sign-in`, `local-admin` and `sign-in-link`.

use super::{EMAIL, Kind, Spec, TENANT, UsageError, is_help, read_flags};
use crate::cli::command::{Command, UserRef};
use crate::cli::sign_in_command::{
    DEFAULT_LINK_DAYS, MAX_LINK_DAYS, OpenLinkRequest, ProviderRequest, SignInCommand,
};

/// The commands' first words, as errors name them.
pub(super) const PROVIDER: &str = "sign-in-provider";
pub(super) const PASSWORDS: &str = "password-sign-in";
pub(super) const LOCAL_ADMIN: &str = "local-admin";
pub(super) const LINK: &str = "sign-in-link";

/// `sign-in-provider set`'s options.
const ISSUER: &str = "--issuer";
const CLIENT_ID: &str = "--client-id";
const SECRET_NAME: &str = "--secret-name";
const LABEL: &str = "--label";
/// `sign-in-link open`'s switch and options.
const ALL: &str = "--all";
const DAYS: &str = "--days";
const DIRECTORY_USER: &str = "--directory-user";

const TENANT_SPEC: Spec = Spec { name: TENANT, kind: Kind::Single };
const EMAIL_SPEC: Spec = Spec { name: EMAIL, kind: Kind::Single };

/// Reads what follows `sign-in-provider`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse_provider(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(PROVIDER))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "set" => parse_set(options),
        "show" => of_tenant("sign-in-provider show", options, |tenant| {
            SignInCommand::ShowProvider { tenant }
        }),
        "remove" => of_tenant("sign-in-provider remove", options, |tenant| {
            SignInCommand::RemoveProvider { tenant }
        }),
        _ => Err(UsageError::UnknownSubcommand { command: PROVIDER, takes: "set, show, remove" }),
    }
}

/// Reads what follows `password-sign-in`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse_passwords(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(PASSWORDS))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "off" => of_tenant("password-sign-in off", options, |tenant| SignInCommand::Passwords {
            tenant,
            is_allowed: false,
        }),
        "on" => of_tenant("password-sign-in on", options, |tenant| SignInCommand::Passwords {
            tenant,
            is_allowed: true,
        }),
        _ => Err(UsageError::UnknownSubcommand { command: PASSWORDS, takes: "off, on" }),
    }
}

/// Reads what follows `local-admin`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse_local_admin(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(LOCAL_ADMIN))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "add" => of_user("local-admin add", options, SignInCommand::AddLocalAdmin),
        "remove" => of_user("local-admin remove", options, SignInCommand::RemoveLocalAdmin),
        "list" => of_tenant("local-admin list", options, |tenant| SignInCommand::ListLocalAdmins {
            tenant,
        }),
        _ => {
            Err(UsageError::UnknownSubcommand { command: LOCAL_ADMIN, takes: "add, remove, list" })
        }
    }
}

/// Reads what follows `sign-in-link`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse_link(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(LINK))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "open" => parse_open(options),
        "remove" => of_user("sign-in-link remove", options, SignInCommand::RemoveLink),
        _ => Err(UsageError::UnknownSubcommand { command: LINK, takes: "open, remove" }),
    }
}

/// A command whose one option is the tenant.
fn of_tenant(
    command: &'static str,
    options: &[String],
    make: fn(String) -> SignInCommand,
) -> Result<Command, UsageError> {
    let mut flags = read_flags(command, options, &[TENANT_SPEC])?;
    if flags.help {
        return Ok(Command::Help);
    }
    Ok(Command::SignIn(make(flags.required(command, TENANT)?)))
}

/// A command on one existing user.
fn of_user(
    command: &'static str,
    options: &[String],
    make: fn(UserRef) -> SignInCommand,
) -> Result<Command, UsageError> {
    let mut flags = read_flags(command, options, &[TENANT_SPEC, EMAIL_SPEC])?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    let email = flags.required(command, EMAIL)?;
    Ok(Command::SignIn(make(UserRef { tenant, email })))
}

fn parse_set(options: &[String]) -> Result<Command, UsageError> {
    let command = "sign-in-provider set";
    let specs = [
        TENANT_SPEC,
        Spec { name: ISSUER, kind: Kind::Single },
        Spec { name: CLIENT_ID, kind: Kind::Single },
        Spec { name: SECRET_NAME, kind: Kind::Single },
        Spec { name: LABEL, kind: Kind::Single },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let request = ProviderRequest {
        tenant: flags.required(command, TENANT)?,
        issuer: flags.required(command, ISSUER)?,
        client_id: flags.required(command, CLIENT_ID)?,
        secret_name: flags.required(command, SECRET_NAME)?,
        label: flags.optional(LABEL),
    };
    Ok(Command::SignIn(SignInCommand::SetProvider(request)))
}

fn parse_open(options: &[String]) -> Result<Command, UsageError> {
    let command = "sign-in-link open";
    let specs = [
        TENANT_SPEC,
        EMAIL_SPEC,
        Spec { name: ALL, kind: Kind::Switch },
        Spec { name: DAYS, kind: Kind::Single },
        Spec { name: DIRECTORY_USER, kind: Kind::Single },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    let email = flags.optional(EMAIL);
    if email.is_some() == flags.switch(ALL) {
        return Err(UsageError::OneOf { command, options: "--email or --all" });
    }
    let directory_user = flags.optional(DIRECTORY_USER);
    if directory_user.is_some() && email.is_none() {
        return Err(UsageError::OnlyWith { option: DIRECTORY_USER, with: EMAIL });
    }
    let days = match flags.optional(DAYS) {
        Some(typed) => link_days(&typed)?,
        None => DEFAULT_LINK_DAYS,
    };
    let request = OpenLinkRequest { tenant, email, directory_user, days };
    Ok(Command::SignIn(SignInCommand::OpenLink(request)))
}

/// `typed` as a number of days linking may stay open.
fn link_days(typed: &str) -> Result<u32, UsageError> {
    let days: Option<u32> = typed.parse().ok();
    days.filter(|days| (1..=MAX_LINK_DAYS).contains(days)).ok_or(UsageError::NotDays(DAYS))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        crate::cli::parse(words.iter().map(OsString::from).collect())
    }

    /// `command`, then the tenant and `more`.
    fn read_for_acme(command: &[&str], more: &[&str]) -> Result<Command, UsageError> {
        read(&[command, &["--tenant", "Acme"][..], more].concat())
    }

    fn acme() -> String {
        "Acme".to_owned()
    }

    fn ana() -> UserRef {
        UserRef { tenant: acme(), email: "ana@example.com".to_owned() }
    }

    const PROVIDER_OPTIONS: [&str; 3] =
        ["--issuer=https://id.example", "--client-id=erpcraft", "--secret-name=acme"];

    #[test]
    fn a_provider_is_set_with_or_without_a_label() {
        let request = |label: Option<&str>| ProviderRequest {
            tenant: acme(),
            issuer: "https://id.example".to_owned(),
            client_id: "erpcraft".to_owned(),
            secret_name: "acme".to_owned(),
            label: label.map(str::to_owned),
        };
        let set = ["sign-in-provider", "set"];
        let expected = |label| Ok(Command::SignIn(SignInCommand::SetProvider(request(label))));
        assert_eq!(read_for_acme(&set, &PROVIDER_OPTIONS), expected(None));
        let labelled = [&PROVIDER_OPTIONS[..], &["--label", "Acme account"]].concat();
        assert_eq!(read_for_acme(&set, &labelled), expected(Some("Acme account")));
    }

    #[test]
    fn the_client_secret_itself_is_no_option() {
        let words = [&PROVIDER_OPTIONS[..], &["--client-secret=hunter2-secret"]].concat();
        let error = read_for_acme(&["sign-in-provider", "set"], &words).unwrap_err();
        assert!(matches!(error, UsageError::UnknownOption { .. }), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }

    #[test]
    fn the_commands_on_a_whole_tenant_are_read() {
        for (words, expected) in [
            (["sign-in-provider", "show"], SignInCommand::ShowProvider { tenant: acme() }),
            (["sign-in-provider", "remove"], SignInCommand::RemoveProvider { tenant: acme() }),
            (
                ["password-sign-in", "off"],
                SignInCommand::Passwords { tenant: acme(), is_allowed: false },
            ),
            (
                ["password-sign-in", "on"],
                SignInCommand::Passwords { tenant: acme(), is_allowed: true },
            ),
            (["local-admin", "list"], SignInCommand::ListLocalAdmins { tenant: acme() }),
        ] {
            assert_eq!(read_for_acme(&words, &[]), Ok(Command::SignIn(expected)), "{words:?}");
            assert!(matches!(read(&words), Err(UsageError::MissingOption { .. })), "{words:?}");
        }
    }

    #[test]
    fn the_commands_on_one_user_are_read() {
        for (words, expected) in [
            (["local-admin", "add"], SignInCommand::AddLocalAdmin(ana())),
            (["local-admin", "remove"], SignInCommand::RemoveLocalAdmin(ana())),
            (["sign-in-link", "remove"], SignInCommand::RemoveLink(ana())),
        ] {
            let read = read_for_acme(&words, &["--email", "ana@example.com"]);
            assert_eq!(read, Ok(Command::SignIn(expected)), "{words:?}");
            let missing = read_for_acme(&words, &[]);
            assert!(matches!(missing, Err(UsageError::MissingOption { .. })), "{words:?}");
        }
    }

    #[test]
    fn linking_is_opened_for_one_user_or_all_for_seven_days_unless_said() {
        let open = |email: Option<&str>, days| {
            let email = email.map(str::to_owned);
            Ok(Command::SignIn(SignInCommand::OpenLink(OpenLinkRequest {
                tenant: acme(),
                email,
                directory_user: None,
                days,
            })))
        };
        let words = ["sign-in-link", "open"];
        let one = read_for_acme(&words, &["--email", "ana@example.com"]);
        assert_eq!(one, open(Some("ana@example.com"), 7));
        assert_eq!(read_for_acme(&words, &["--all", "--days", "90"]), open(None, 90));
    }

    #[test]
    fn linking_may_name_the_directory_account_of_one_user_but_not_of_all() {
        let words = ["sign-in-link", "open"];
        let named = read_for_acme(&words, &["--email=ana@example.com", "--directory-user", "ana"]);
        let Ok(Command::SignIn(SignInCommand::OpenLink(request))) = named else {
            panic!("{named:?}")
        };
        assert_eq!(request.directory_user.as_deref(), Some("ana"));
        let error = read_for_acme(&words, &["--all", "--directory-user=ana"]).unwrap_err();
        assert_eq!(error.to_string(), "--directory-user needs --email");
    }

    #[test]
    fn linking_needs_one_user_or_all_and_not_both() {
        let words = ["sign-in-link", "open"];
        for more in [&[][..], &["--email=ana@example.com", "--all"]] {
            let error = read_for_acme(&words, more).unwrap_err();
            assert_eq!(error.to_string(), "`sign-in-link open` needs either --email or --all");
        }
    }

    #[test]
    fn days_out_of_range_are_refused_without_repeating_them() {
        for typed in ["", "0", "91", "-1", "1.5", "a week"] {
            let days = format!("--days={typed}");
            let error = read_for_acme(&["sign-in-link", "open"], &["--all", &days]).unwrap_err();
            assert_eq!(error, UsageError::NotDays("--days"), "{typed:?}");
            assert_eq!(error.to_string(), "--days takes a whole number of days, from 1 to 90");
        }
    }

    #[test]
    fn a_missing_or_unknown_subcommand_is_refused_and_help_is_given() {
        for command in [PROVIDER, PASSWORDS, LOCAL_ADMIN, LINK] {
            assert_eq!(read(&[command]), Err(UsageError::MissingSubcommand(command)));
            assert_eq!(read(&[command, "--help"]), Ok(Command::Help));
            let unknown = read(&[command, "hunter2-secret"]).unwrap_err();
            assert!(matches!(unknown, UsageError::UnknownSubcommand { .. }), "{unknown:?}");
            assert!(!unknown.to_string().contains("hunter2"));
        }
        assert_eq!(read(&["sign-in-provider", "set", "-h"]), Ok(Command::Help));
        assert_eq!(read(&["sign-in-link", "open", "--all", "-h"]), Ok(Command::Help));
    }
}
