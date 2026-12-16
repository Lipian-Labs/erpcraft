// SPDX-License-Identifier: AGPL-3.0-only
//! Reading `sign-in-directory`: `set`, and `check`, which tries the directory without changing
//! anything. Neither takes the service account's password: the server and `check` read it from
//! the folder of secrets, by the name `--secret-name` gives.

use erpcraft_directory::{DirectoryKind, Security};

use super::{Kind, Spec, TENANT, UsageError, is_help, read_flags};
use crate::cli::command::Command;
use crate::cli::sign_in_command::{CheckRequest, DirectoryRequest, SignInCommand};

/// The command's first word, as errors name it.
pub(super) const DIRECTORY: &str = "sign-in-directory";

/// `sign-in-directory set`'s options.
const KIND: &str = "--kind";
const SERVER: &str = "--server";
const START_TLS: &str = "--start-tls";
const BASE_DN: &str = "--base-dn";
const BIND_DN: &str = "--bind-dn";
const SECRET_NAME: &str = "--secret-name";
const CA_NAME: &str = "--ca-name";
const LABEL: &str = "--label";
/// `sign-in-directory check`'s option.
const USER: &str = "--user";

const TENANT_SPEC: Spec = Spec { name: TENANT, kind: Kind::Single };

/// Reads what follows `sign-in-directory`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(DIRECTORY))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "set" => parse_set(options),
        "check" => parse_check(options),
        _ => Err(UsageError::UnknownSubcommand { command: DIRECTORY, takes: "set, check" }),
    }
}

fn parse_set(options: &[String]) -> Result<Command, UsageError> {
    let command = "sign-in-directory set";
    let specs = [
        TENANT_SPEC,
        Spec { name: KIND, kind: Kind::Single },
        Spec { name: SERVER, kind: Kind::Repeated },
        Spec { name: START_TLS, kind: Kind::Switch },
        Spec { name: BASE_DN, kind: Kind::Single },
        Spec { name: BIND_DN, kind: Kind::Single },
        Spec { name: SECRET_NAME, kind: Kind::Single },
        Spec { name: CA_NAME, kind: Kind::Single },
        Spec { name: LABEL, kind: Kind::Single },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let servers = flags.all(SERVER);
    if servers.is_empty() {
        return Err(UsageError::MissingOption { command, option: SERVER });
    }
    let kind = DirectoryKind::from_word(&flags.required(command, KIND)?)
        .ok_or(UsageError::NotDirectoryKind(KIND))?;
    let security = if flags.switch(START_TLS) { Security::StartTls } else { Security::Ldaps };
    let request = DirectoryRequest {
        tenant: flags.required(command, TENANT)?,
        kind,
        security,
        servers,
        base_dn: flags.required(command, BASE_DN)?,
        bind_dn: flags.required(command, BIND_DN)?,
        secret_name: flags.required(command, SECRET_NAME)?,
        ca_name: flags.optional(CA_NAME),
        label: flags.optional(LABEL),
    };
    Ok(Command::SignIn(SignInCommand::SetDirectory(request)))
}

fn parse_check(options: &[String]) -> Result<Command, UsageError> {
    let command = "sign-in-directory check";
    let specs = [TENANT_SPEC, Spec { name: USER, kind: Kind::Single }];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let request =
        CheckRequest { tenant: flags.required(command, TENANT)?, user: flags.optional(USER) };
    Ok(Command::SignIn(SignInCommand::CheckDirectory(request)))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        crate::cli::parse(words.iter().map(OsString::from).collect())
    }

    const SET: [&str; 2] = ["sign-in-directory", "set"];

    /// Every required option of `set`, for Acme's Active Directory.
    const REQUIRED: [&str; 13] = [
        "--tenant",
        "Acme",
        "--kind",
        "active-directory",
        "--server",
        "dc1.example.com",
        "--base-dn",
        "DC=example,DC=com",
        "--bind-dn",
        "CN=erpcraft-reader,OU=Service,DC=example,DC=com",
        "--secret-name",
        "acme-directory",
        "--server=dc2.example.com:636",
    ];

    fn required() -> Vec<&'static str> {
        REQUIRED.to_vec()
    }

    fn expected() -> DirectoryRequest {
        DirectoryRequest {
            tenant: "Acme".to_owned(),
            kind: DirectoryKind::ActiveDirectory,
            security: Security::Ldaps,
            servers: vec!["dc1.example.com".to_owned(), "dc2.example.com:636".to_owned()],
            base_dn: "DC=example,DC=com".to_owned(),
            bind_dn: "CN=erpcraft-reader,OU=Service,DC=example,DC=com".to_owned(),
            secret_name: "acme-directory".to_owned(),
            ca_name: None,
            label: None,
        }
    }

    fn set(more: &[&str]) -> Result<Command, UsageError> {
        read(&[&SET[..], &required(), more].concat())
    }

    #[test]
    fn a_directory_is_set_over_ldaps_with_its_servers_in_order() {
        let read = set(&[]);
        assert_eq!(read, Ok(Command::SignIn(SignInCommand::SetDirectory(expected()))));
    }

    #[test]
    fn start_tls_a_ca_and_a_label_are_taken() {
        let more = ["--start-tls", "--ca-name", "acme-ca", "--label", "Contoso account"];
        let wanted = DirectoryRequest {
            security: Security::StartTls,
            ca_name: Some("acme-ca".to_owned()),
            label: Some("Contoso account".to_owned()),
            ..expected()
        };
        assert_eq!(set(&more), Ok(Command::SignIn(SignInCommand::SetDirectory(wanted))));
    }

    #[test]
    fn every_kind_is_read_by_its_word() {
        for kind in DirectoryKind::ALL {
            let words: Vec<&str> = required()
                .into_iter()
                .map(|word| if word == "active-directory" { kind.as_str() } else { word })
                .collect();
            let Ok(Command::SignIn(SignInCommand::SetDirectory(request))) =
                read(&[&SET[..], &words].concat())
            else {
                panic!("{kind:?} was not read");
            };
            assert_eq!(request.kind, kind);
        }
    }

    #[test]
    fn an_unknown_kind_is_refused_without_repeating_it() {
        let words: Vec<&str> = required()
            .into_iter()
            .map(|word| if word == "active-directory" { "hunter2-secret" } else { word })
            .collect();
        let error = read(&[&SET[..], &words].concat()).unwrap_err();
        assert_eq!(error, UsageError::NotDirectoryKind("--kind"));
        assert_eq!(error.to_string(), "--kind takes active-directory, openldap, freeipa or 389ds");
    }

    #[test]
    fn a_directory_needs_a_server_and_each_required_option() {
        let error = read(&[&SET[..], &["--tenant", "Acme", "--kind", "openldap"]].concat());
        assert_eq!(
            error,
            Err(UsageError::MissingOption { command: "sign-in-directory set", option: "--server" })
        );
        for option in ["--kind", "--base-dn", "--bind-dn", "--secret-name", "--tenant"] {
            let mut words = required();
            let at = words.iter().position(|word| *word == option).unwrap();
            words.drain(at..at.saturating_add(2));
            let error = read(&[&SET[..], &words].concat()).unwrap_err();
            assert!(matches!(error, UsageError::MissingOption { .. }), "{option}: {error:?}");
        }
    }

    #[test]
    fn the_service_accounts_password_is_no_option() {
        for word in ["--bind-password=hunter2-secret", "--password=hunter2-secret"] {
            let error = set(&[word]).unwrap_err();
            assert!(!format!("{error} {error:?}").contains("hunter2"), "{error:?}");
        }
    }

    #[test]
    fn a_check_is_read_with_or_without_a_user() {
        let check = |user: Option<&str>| {
            let user = user.map(str::to_owned);
            Ok(Command::SignIn(SignInCommand::CheckDirectory(CheckRequest {
                tenant: "Acme".to_owned(),
                user,
            })))
        };
        let words = ["sign-in-directory", "check", "--tenant", "Acme"];
        assert_eq!(read(&words), check(None));
        assert_eq!(
            read(&[&words[..], &["--user", "CONTOSO\\ana"]].concat()),
            check(Some("CONTOSO\\ana"))
        );
        let missing = read(&["sign-in-directory", "check"]);
        assert!(matches!(missing, Err(UsageError::MissingOption { .. })), "{missing:?}");
    }

    #[test]
    fn a_missing_or_unknown_subcommand_is_refused_and_help_is_given() {
        assert_eq!(read(&[DIRECTORY]), Err(UsageError::MissingSubcommand(DIRECTORY)));
        assert_eq!(read(&[DIRECTORY, "-h"]), Ok(Command::Help));
        assert_eq!(read(&[DIRECTORY, "check", "--help"]), Ok(Command::Help));
        let unknown = read(&[DIRECTORY, "hunter2-secret"]).unwrap_err();
        assert!(matches!(unknown, UsageError::UnknownSubcommand { .. }), "{unknown:?}");
        assert!(!unknown.to_string().contains("hunter2"));
    }
}
