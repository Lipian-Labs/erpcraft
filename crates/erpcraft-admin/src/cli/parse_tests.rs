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
    // Without the option, the wait is the default: 60 seconds.
    assert_eq!(read(&["migrate"]), Ok(Command::Migrate { lock_wait: LockWait::seconds(60) }));
    assert_eq!(read(&["migrate", "--status"]), Ok(Command::MigrateStatus));
}

#[test]
fn the_wait_for_the_migration_lock_is_read_in_seconds() {
    fn waiting(seconds: u32) -> Result<Command, UsageError> {
        Ok(Command::Migrate { lock_wait: LockWait::seconds(seconds) })
    }
    assert_eq!(read(&["migrate", "--lock-timeout", "5"]), waiting(5));
    assert_eq!(read(&["migrate", "--lock-timeout=300"]), waiting(300));
    assert_eq!(read(&["migrate", "--lock-timeout", "0"]), waiting(0));
    assert_eq!(read(&["migrate", "--lock-timeout=2147483"]), waiting(2_147_483));
}

#[test]
fn a_wait_that_is_not_whole_seconds_is_refused_without_repeating_it() {
    let refused: Result<Command, UsageError> = Err(UsageError::NotSeconds("--lock-timeout"));
    for typed in ["soon", "-1", "1.5", "", "4294967296", "2147484", "hunter2-secret"] {
        let option = format!("--lock-timeout={typed}");
        assert_eq!(read(&["migrate", &option]), refused, "{typed:?}");
    }
    let error = read(&["migrate", "--lock-timeout", "hunter2-secret"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "--lock-timeout takes a whole number of seconds, from 0 to 2147483"
    );
    assert_eq!(
        read(&["migrate", "--lock-timeout"]),
        Err(UsageError::MissingValue("--lock-timeout"))
    );
    let twice = ["migrate", "--lock-timeout", "1", "--lock-timeout", "2"];
    assert_eq!(read(&twice), Err(UsageError::Repeated("--lock-timeout")));
}

#[test]
fn the_status_takes_no_wait_because_it_takes_no_lock() {
    let refused =
        UsageError::UnknownOption { command: "migrate --status", takes: "no options".to_owned() };
    assert_eq!(read(&["migrate", "--status", "--lock-timeout", "5"]), Err(refused.clone()));
    assert_eq!(read(&["migrate", "--lock-timeout=5", "--status"]), Err(refused));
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
fn help_and_version_are_read_where_a_command_or_option_is_expected() {
    for words in [
        &["--help"][..],
        &["help"],
        &["-h"],
        &["tenant", "-h"],
        &["user", "--help"],
        &["user", "create", "-h"],
        &["user", "create", "--tenant", "Acme", "--help"],
        &["tenant", "list", "-h"],
        &["migrate", "--status", "-h"],
        &["--version", "-h"],
    ] {
        assert_eq!(read(words), Ok(Command::Help), "{words:?}");
    }
    assert_eq!(read(&["--version"]), Ok(Command::Version));
}

#[test]
fn help_words_as_option_values_are_values() {
    let expected = Command::TenantCreate { name: "-h".to_owned() };
    assert_eq!(read(&["tenant", "create", "--name", "-h"]), Ok(expected));
    let expected = Command::TenantCreate { name: "--help".to_owned() };
    assert_eq!(read(&["tenant", "create", "--name=--help"]), Ok(expected));
    let words = ["user", "create", "--tenant", "Acme", "--email", "-h", "--full-name", "Ana"];
    let Ok(Command::UserCreate(user)) = read(&words) else { panic!("a user command") };
    assert_eq!(user.email, "-h");
}

#[test]
fn missing_commands_and_subcommands_are_named() {
    assert_eq!(read(&[]), Err(UsageError::MissingCommand));
    assert_eq!(read(&["tenant"]), Err(UsageError::MissingSubcommand("tenant")));
    assert_eq!(read(&["user"]), Err(UsageError::MissingSubcommand("user")));
    assert_eq!(read(&["migrat"]), Err(UsageError::UnknownCommand));
    let unknown = UsageError::UnknownSubcommand { command: "tenant", takes: "create, list" };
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
        UsageError::UnknownOption { command: "tenant list", takes: "no options".to_owned() };
    assert_eq!(error, expected);
    assert!(!error.to_string().contains("colour"));
    let error = read(&["tenant", "create", "--nmae", "Acme"]).unwrap_err();
    assert_eq!(error.to_string(), "`tenant create` does not take that option; it takes --name");
}

#[test]
fn no_usage_error_repeats_a_typed_word() {
    let secret = "hunter2-secret";
    let dashed = format!("--{secret}");
    let cases: [Vec<&str>; 6] = [
        vec![secret],
        vec![&dashed],
        vec!["tenant", secret],
        vec!["user", &dashed],
        vec!["tenant", "list", &dashed],
        vec!["migrate", secret],
    ];
    for words in cases {
        let error = read(&words).unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("hunter2"), "{words:?}: {shown}");
    }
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
        let in_place = ["user", "create", "--tenant", "Acme", word];
        // Where a command or subcommand is expected too, not only among the options.
        for words in [&in_place[..], &[word], &["user", word], &["tenant", "create", word]] {
            let error = read(words).unwrap_err();
            assert_eq!(error, UsageError::PasswordArgument, "{words:?}");
            assert!(!format!("{error} {error:?}").contains("hunter2"));
        }
    }
}

/// The user every command on an existing user is given in these tests.
fn ana() -> UserRef {
    UserRef { tenant: "Acme".to_owned(), email: "ana@example.com".to_owned() }
}

#[test]
fn the_commands_on_an_existing_user_are_read_in_both_option_forms() {
    let spaced = ["--tenant", "Acme", "--email", "ana@example.com"];
    let equals = ["--email=ana@example.com", "--tenant=Acme"];
    for options in [&spaced[..], &equals[..]] {
        let read_as = |sub: &'static str| read(&[&["user", sub][..], options].concat());
        assert_eq!(read_as("disable"), Ok(Command::UserDisable(ana())));
        assert_eq!(read_as("enable"), Ok(Command::UserEnable(ana())));
        assert_eq!(read_as("reset-password"), Ok(Command::UserResetPassword(ana())));
        assert_eq!(read_as("reset-two-factor"), Ok(Command::UserResetTwoFactor(ana())));
    }
}

#[test]
fn a_command_on_an_existing_user_needs_the_tenant_and_the_email() {
    for (sub, command) in [
        ("disable", "user disable"),
        ("enable", "user enable"),
        ("reset-password", "user reset-password"),
        ("reset-two-factor", "user reset-two-factor"),
    ] {
        let no_email = UsageError::MissingOption { command, option: "--email" };
        assert_eq!(read(&["user", sub, "--tenant", "Acme"]), Err(no_email));
        let no_tenant = UsageError::MissingOption { command, option: "--tenant" };
        assert_eq!(read(&["user", sub, "--email", "ana@example.com"]), Err(no_tenant));
        assert_eq!(read(&["user", sub, "--help"]), Ok(Command::Help));
    }
}

#[test]
fn a_command_on_an_existing_user_takes_nothing_else() {
    let takes = "--tenant, --email".to_owned();
    let unknown = UsageError::UnknownOption { command: "user disable", takes: takes.clone() };
    assert_eq!(read(&["user", "disable", "--full-name", "Ana Example"]), Err(unknown));
    let unknown = UsageError::UnknownOption { command: "user reset-password", takes };
    assert_eq!(read(&["user", "reset-password", "--role", "All"]), Err(unknown));
    let twice = ["user", "enable", "--tenant", "Acme", "--tenant", "Other"];
    assert_eq!(read(&twice), Err(UsageError::Repeated("--tenant")));
    let stray = ["user", "reset-password", "--tenant", "Acme", "--email", "a@b.example", "word"];
    assert_eq!(read(&stray), Err(UsageError::UnexpectedArgument("user reset-password")));
}

#[test]
fn a_new_password_is_never_an_argument_of_reset_password() {
    let base = ["user", "reset-password", "--tenant", "Acme", "--email", "ana@example.com"];
    for word in ["--password", "--password=hunter2-secret", "--password-file=secret.txt"] {
        let words = [&base[..], &[word][..]].concat();
        assert_eq!(read(&words), Err(UsageError::PasswordArgument));
    }
}

#[test]
fn an_unknown_user_subcommand_lists_the_five() {
    let unknown = UsageError::UnknownSubcommand {
        command: "user",
        takes: "create, disable, enable, reset-password, reset-two-factor",
    };
    assert_eq!(read(&["user", "delete"]), Err(unknown.clone()));
    assert_eq!(
        unknown.to_string(),
        "unknown subcommand of `user`; it takes create, disable, enable, reset-password, \
         reset-two-factor"
    );
}

#[cfg(unix)]
#[test]
fn an_argument_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStringExt;
    let bad = OsString::from_vec(vec![0x66, 0x6f, 0x80]);
    assert_eq!(parse(vec![OsString::from("tenant"), bad]), Err(UsageError::NotUnicode));
}
