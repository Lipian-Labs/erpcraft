// SPDX-License-Identifier: AGPL-3.0-only
//! Who runs the program, for the audit rows of what it creates and changes: no ERPCraft user is
//! signed in, so each row names the program ([`PROGRAM`]) and the operating-system account that
//! ran it (erpcraft-audit's `Operator`).
//!
//! The account's name is read from the environment, the same way on every platform: the first
//! of [`OS_USER_VARS`] that holds text (`USER` and `LOGNAME` are set by a login on Linux and
//! macOS, `USERNAME` on Windows). No system call asks the operating system itself: that needs an
//! API of one platform or the other, and `unsafe`. So the name is what the environment says: under
//! `sudo` it is the account the program runs as, and someone who changes the variable changes the
//! name. The audit row is a record of an administrator who already holds the runner's password,
//! not a defence against them. With no variable set the row says `unknown`
//! (erpcraft-audit's `UNKNOWN_OS_USER`).

use std::ffi::OsString;
use std::path::PathBuf;

use erpcraft_audit::Operator;
use sqlx::postgres::PgPool;

use crate::error::AdminError;

/// The program's name in an audit row's `system_actor`: a lower snake case word, so the hyphen of
/// `erpcraft-admin` is an underscore.
pub const PROGRAM: &str = "erpcraft_admin";

/// The environment variables that name the account, in the order they are tried.
pub const OS_USER_VARS: [&str; 3] = ["USER", "LOGNAME", "USERNAME"];

/// The folder of secrets, the server's variable: `sign-in-directory check` and
/// `sign-in-link open --directory-user` read the service account's password and the CA certificates
/// from it, as the server does.
pub const SECRETS_DIR_VAR: &str = "ERPCRAFT_SECRETS_DIR";

/// What a tenant, user or agent key command works with: the database, and who runs the program.
#[derive(Debug, Clone)]
pub struct Admin {
    /// The pool of the migration runner's connection (a handle: a clone is the same pool).
    pub pool: PgPool,
    /// Who the audit rows name.
    pub operator: Operator,
    /// The folder of secrets ([`SECRETS_DIR_VAR`]), when it is set. Only
    /// `sign-in-directory check` and `sign-in-link open --directory-user` read it.
    pub secrets_dir: Option<PathBuf>,
}

/// The account's name from the environment, read through `lookup` (`std::env::var_os` in the
/// program): the value of the first of [`OS_USER_VARS`] that is Unicode and not blank, or the
/// empty text when none is, which [`operator_named`] turns into `unknown`.
pub fn os_user_from(lookup: impl Fn(&'static str) -> Option<OsString>) -> String {
    OS_USER_VARS
        .iter()
        .filter_map(|&name| lookup(name)?.into_string().ok())
        .find(|value| !value.trim().is_empty())
        .unwrap_or_default()
}

/// The operator of this program running as the account `os_user`.
///
/// # Errors
/// [`AdminError::Audit`] if [`PROGRAM`] were no system actor's name; a test keeps that from
/// happening.
pub fn operator_named(os_user: &str) -> Result<Operator, AdminError> {
    Operator::new(PROGRAM, os_user).map_err(AdminError::Audit)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An environment holding `set`.
    fn environment(set: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        let set = set.to_vec();
        move |name| set.iter().find(|(var, _)| *var == name).map(|(_, value)| OsString::from(value))
    }

    #[test]
    fn the_first_variable_that_holds_text_names_the_account() {
        assert_eq!(os_user_from(environment(&[("USER", "ana"), ("USERNAME", "other")])), "ana");
        assert_eq!(os_user_from(environment(&[("LOGNAME", "ana")])), "ana");
        assert_eq!(os_user_from(environment(&[("USERNAME", "EXAMPLE\\ana")])), "EXAMPLE\\ana");
        assert_eq!(os_user_from(environment(&[("USER", "  "), ("USERNAME", "ana")])), "ana");
    }

    #[test]
    fn no_variable_gives_no_name_and_the_row_says_unknown() {
        let nothing = os_user_from(environment(&[]));
        assert_eq!(nothing, "");
        assert_eq!(operator_named(&nothing).expect("an operator").os_user(), "unknown");
    }

    #[cfg(unix)]
    #[test]
    fn a_variable_that_is_not_unicode_is_passed_over() {
        use std::os::unix::ffi::OsStringExt;
        let lookup = |name: &str| match name {
            "USER" => Some(OsString::from_vec(vec![0x66, 0x6f, 0x80])),
            "LOGNAME" => Some(OsString::from("ana")),
            _ => None,
        };
        assert_eq!(os_user_from(lookup), "ana");
    }

    #[test]
    fn the_operator_names_the_program_and_the_account() {
        let operator = operator_named("ana").expect("an operator");
        assert_eq!((operator.program(), operator.os_user()), ("erpcraft_admin", "ana"));
    }
}
