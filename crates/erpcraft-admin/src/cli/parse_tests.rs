// SPDX-License-Identifier: AGPL-3.0-only
//! Tests of reading the command line.

use std::ffi::OsString;

use super::*;

fn args(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

fn read(words: &[&str]) -> Result<Command, UsageError> {
    parse(args(words))
}

fn user(roles: &[&str]) -> Command {
    Command::UserCreate(NewAdminUser {
        tenant: "Acme".to_owned(),
        email: "ana@example.com".to_owned(),
        full_name: "Ana Example".to_owned(),
        roles: roles.iter().map(|role| (*role).to_owned()).collect(),
    })
}

#[test]
fn migrate_and_its_status_are_read() {
    assert_eq!(read(&["migrate"]), Ok(Command::Migrate));
    assert_eq!(read(&["migrate", "--status"]), Ok(Command::MigrateStatus));
}

#[test]
fn tenant_commands_are_read_in_both_option_forms() {
    let expected = Command::TenantCreate { name: "Acme Ltd".to_owned() };
    assert_eq!(read(&["tenant", "create", "--name", "Acme Ltd"]), Ok(expected.clone()));
    assert_eq!(read(&["tenant", "create", "--name=Acme Ltd"]), Ok(expected));
    assert_eq!(read(&["tenant", "list"]), Ok(Command::TenantList));
}

#[test]
fn a_new_user_gets_system_manager_when_no_role_is_given() {
    let words = [
        "user",
        "create",
        "--tenant",
        "Acme",
        "--email",
        "ana@example.com",
        "--full-name",
        "Ana Example",
    ];
    assert_eq!(read(&words), Ok(user(&[DEFAULT_ROLE])));
}

#[test]
fn roles_are_kept_in_order_once_each() {
    let words = [
        "user",
        "create",
        "--role",
        "Accounts User",
        "--tenant",
        "Acme",
        "--email=ana@example.com",
        "--full-name",
        "Ana Example",
        "--role",
        "System Manager",
        "--role=Accounts User",
    ];
    assert_eq!(read(&words), Ok(user(&["Accounts User", "System Manager"])));
}

#[test]
fn help_and_version_are_read_anywhere_they_belong() {
    assert_eq!(read(&["--help"]), Ok(Command::Help));
    assert_eq!(read(&["help"]), Ok(Command::Help));
    assert_eq!(read(&["user", "create", "-h"]), Ok(Command::Help));
    assert_eq!(read(&["--version"]), Ok(Command::Version));
}

#[test]
fn missing_commands_and_subcommands_are_named() {
    assert_eq!(read(&[]), Err(UsageError::MissingCommand));
    assert_eq!(read(&["tenant"]), Err(UsageError::MissingSubcommand("tenant")));
    assert_eq!(read(&["user"]), Err(UsageError::MissingSubcommand("user")));
    assert_eq!(read(&["migrat"]), Err(UsageError::UnknownCommand("migrat".to_owned())));
    let unknown = UsageError::UnknownSubcommand { command: "tenant", word: "drop".to_owned() };
    assert_eq!(read(&["tenant", "drop"]), Err(unknown));
}

#[test]
fn a_required_option_left_out_is_named() {
    let missing = UsageError::MissingOption { command: "tenant create", option: "--name" };
    assert_eq!(read(&["tenant", "create"]), Err(missing));
    let words = ["user", "create", "--tenant", "Acme", "--email", "ana@example.com"];
    let missing = UsageError::MissingOption { command: "user create", option: "--full-name" };
    assert_eq!(read(&words), Err(missing));
}

#[test]
fn an_option_without_its_value_is_refused() {
    assert_eq!(read(&["tenant", "create", "--name"]), Err(UsageError::MissingValue("--name")));
    let words = ["user", "create", "--tenant", "--email", "ana@example.com"];
    assert_eq!(read(&words), Err(UsageError::MissingValue("--tenant")));
}

#[test]
fn a_value_starting_with_dashes_is_taken_in_the_equals_form() {
    let expected = Command::TenantCreate { name: "--odd".to_owned() };
    assert_eq!(read(&["tenant", "create", "--name=--odd"]), Ok(expected));
}

#[test]
fn a_single_option_given_twice_is_refused() {
    let words = ["tenant", "create", "--name", "A", "--name", "B"];
    assert_eq!(read(&words), Err(UsageError::Repeated("--name")));
}

#[test]
fn a_switch_given_a_value_is_refused() {
    let words = ["migrate", "--status=yes"];
    assert_eq!(read(&words), Err(UsageError::SwitchWithValue("--status")));
}

#[test]
fn unknown_options_are_named_without_their_values() {
    let error = read(&["tenant", "list", "--colour=red"]).unwrap_err();
    let expected =
        UsageError::UnknownOption { command: "tenant list", option: "--colour".to_owned() };
    assert_eq!(error, expected);
    assert!(!error.to_string().contains("red"));
}

#[test]
fn a_stray_word_is_refused_without_repeating_it() {
    let words = ["tenant", "create", "--name", "Acme", "hunter2-secret"];
    let error = read(&words).unwrap_err();
    assert_eq!(error, UsageError::UnexpectedArgument("tenant create"));
    assert!(!error.to_string().contains("hunter2"));
}

#[test]
fn a_password_option_is_refused_without_repeating_it() {
    for word in ["--password", "--password=hunter2-secret", "--password-file"] {
        let words = ["user", "create", "--tenant", "Acme", word];
        let error = read(&words).unwrap_err();
        assert_eq!(error, UsageError::PasswordArgument, "{word}");
        assert!(!error.to_string().contains("hunter2"));
    }
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStringExt;
    let bad = OsString::from_vec(vec![0x66, 0x6f, 0x80]);
    assert_eq!(parse(vec![OsString::from("tenant"), bad]), Err(UsageError::NotUnicode));
}
