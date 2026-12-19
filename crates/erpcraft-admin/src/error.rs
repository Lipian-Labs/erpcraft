// SPDX-License-Identifier: AGPL-3.0-only
//! [`AdminError`]: everything a command can fail with, and the exit code each one gives. No
//! message repeats the database URL or a password.

use erpcraft_audit::AuditLogError;
use erpcraft_auth::AuthError;
use erpcraft_db::{RemoteEndpoint, TlsCheckError};
use erpcraft_meta::MetaError;
use erpcraft_secrets::SecretError;
use sqlx::migrate::MigrateError;
use thiserror::Error;

use crate::cli::UsageError;
use crate::connect::DATABASE_URL_VAR;
use crate::exit::Exit;
use crate::operator::SECRETS_DIR_VAR;
use crate::password::PasswordError;
use crate::privileges::MissingPrivilege;

/// Why a command failed.
#[derive(Debug, Error)]
pub enum AdminError {
    /// The command line could not be read.
    #[error(transparent)]
    Usage(#[from] UsageError),
    /// The database URL's variable is not set.
    #[error("{var} is not set", var = DATABASE_URL_VAR)]
    DatabaseUrlMissing,
    /// The database URL could not be read. Its parse error is not kept: it could repeat the URL,
    /// password and all.
    #[error("{var} is not a valid Postgres URL", var = DATABASE_URL_VAR)]
    DatabaseUrlInvalid,
    /// The connection would leave this machine without the URL naming its TLS mode, so the
    /// runner's password could travel in clear (sqlx's default, `prefer`, falls back to plaintext).
    /// erpcraft-db's `check_tls` decides it.
    #[error(
        "{var} reaches {0} without naming sslmode: add sslmode=verify-full to the URL (or name a \
         weaker mode on purpose), so the runner's password never travels in clear",
        var = DATABASE_URL_VAR
    )]
    DatabaseUrlWithoutTls(RemoteEndpoint),
    /// The database could not be reached or refused the login.
    #[error("could not connect to the database named by {var}", var = DATABASE_URL_VAR)]
    Connect(#[source] sqlx::Error),
    /// The connecting role lacks what the command needs.
    #[error(transparent)]
    Privilege(#[from] MissingPrivilege),
    /// A migration applied to the database differs from the one this program embeds.
    #[error(
        "migration {version} was applied with different contents than this program holds: an \
         applied migration must never be edited; use the program built with the database's \
         migrations"
    )]
    MigrationModified {
        /// The migration's version.
        version: i64,
    },
    /// The database holds a migration this program does not know.
    #[error(
        "the database holds migration {version}, which this program does not: it is older than \
         the database; use the newer program"
    )]
    MigrationUnknown {
        /// The migration's version.
        version: i64,
    },
    /// A migration is recorded as failed.
    #[error("migration {version} is recorded as failed; it needs a person to look at it")]
    MigrationFailed {
        /// The migration's version.
        version: i64,
    },
    /// A migration could not be applied; it was rolled back.
    #[error("migration {version} could not be applied and was rolled back")]
    MigrationNotApplied {
        /// The migration's version.
        version: i64,
        /// Why.
        #[source]
        source: sqlx::Error,
    },
    /// Another session held the migration lock for longer than `migrate` waits.
    #[error(
        "another migration is running: its lock was not released within {waited_secs} second(s), \
         so nothing was applied; run `erpcraft-admin migrate` again when it has finished, or wait \
         longer with --lock-timeout <seconds>"
    )]
    MigrationRunning {
        /// How long this run waited, in seconds.
        waited_secs: u32,
        /// What the database ended the wait with.
        #[source]
        source: MigrateError,
    },
    /// The migrator failed otherwise.
    #[error("the migrations could not be run")]
    Migrate(#[source] MigrateError),
    /// Tenants and users need every migration applied first.
    #[error(
        "the database lacks {pending} migration(s) this program holds: run `erpcraft-admin \
         migrate` first"
    )]
    NotMigrated {
        /// How many.
        pending: usize,
    },
    /// The tenant's name is not one the program takes.
    #[error("the tenant name {0}")]
    InvalidTenantName(&'static str),
    /// A tenant has the name already.
    #[error("a tenant named {0:?} exists already; nothing changed")]
    TenantExists(String),
    /// No tenant has the name.
    #[error("no tenant is named {0:?}")]
    UnknownTenant(String),
    /// The tenant has no role of that name.
    #[error("the tenant has no role named {0:?}")]
    UnknownRole(String),
    /// The role is disabled.
    #[error("the role {0:?} is disabled")]
    RoleDisabled(String),
    /// The tenant has a user with the email.
    #[error("the tenant has a user with the email {0:?} already; nothing changed")]
    UserExists(String),
    /// The tenant has no user with the email.
    #[error("the tenant {tenant:?} has no user with the email {email:?}; nothing changed")]
    UnknownUser {
        /// The tenant's name, as given.
        tenant: String,
        /// The email looked for (trimmed and lower-cased, as users are stored).
        email: String,
    },
    /// An agent key was asked for a user who is disabled: it would be refused at once.
    #[error(
        "the user with the email {email:?} in the tenant {tenant:?} is disabled, so an agent key \
         of theirs would be refused; nothing changed (`erpcraft-admin user enable` enables them)"
    )]
    UserDisabled {
        /// The tenant's name, as given.
        tenant: String,
        /// The email looked for.
        email: String,
    },
    /// The tenant has no agent key with the id.
    #[error("the tenant {tenant:?} has no agent key with the id {id}; nothing changed")]
    UnknownAgentKey {
        /// The tenant's name, as given.
        tenant: String,
        /// The id looked for.
        id: i64,
    },
    /// The tenant has no counter for the prefix (and pattern) given.
    #[error(
        "the tenant {tenant:?} has no numbering series counter for {counter}; a counter is made \
         when the first record is named from it, and `series list` shows those there are; \
         nothing changed"
    )]
    UnknownSeries {
        /// The tenant's name, as given.
        tenant: String,
        /// Which counter was looked for: the prefix, and the pattern when one was given.
        counter: String,
    },
    /// More than one pattern counts under the prefix, and no pattern was given.
    #[error(
        "the prefix {prefix:?} is counted under {count} series patterns; name one with --series \
         (`series list` shows them); nothing changed"
    )]
    AmbiguousSeries {
        /// The prefix, as given.
        prefix: String,
        /// How many patterns count under it.
        count: usize,
    },
    /// The next number asked for is one the counter has given out already.
    #[error(
        "the counter of the prefix {prefix:?} has given out every number up to {last_given}, so \
         the next can't be {asked}: a counter never moves back to a number already used; \
         nothing changed"
    )]
    SeriesBelowUsed {
        /// The prefix, as given.
        prefix: String,
        /// The last number the counter gave out.
        last_given: i64,
        /// The next number asked for.
        asked: i64,
    },
    /// A stored time is outside the calendar, so it can't be shown.
    #[error("a stored time is out of range")]
    TimeOutOfRange(#[source] jiff::Error),
    /// The account a password was asked for is no longer the one the tenant and email name.
    #[error(
        "the user with the email {email:?} in the tenant {tenant:?} was replaced by another \
         account while the password was typed; nothing changed, run the command again"
    )]
    UserReplaced {
        /// The tenant's name, as given.
        tenant: String,
        /// The email looked for.
        email: String,
    },
    /// The audit row of a change could not be written; the change was rolled back with it.
    #[error("the audit row could not be written, so nothing was changed")]
    Audit(#[source] AuditLogError),
    /// The record types the audit rows are worked out by were refused (a bad build).
    #[error("the record types could not be read")]
    RecordTypes(#[source] MetaError),
    /// The password could not be read.
    #[error(transparent)]
    Password(#[from] PasswordError),
    /// erpcraft-auth refused the user or the password, or failed.
    #[error(transparent)]
    Auth(AuthError),
    /// `sign-in-directory check` or `sign-in-link open --directory-user` without the folder of
    /// secrets.
    #[error(
        "{var} is not set: asking the directory needs the service account's password from that \
         folder, as the server does",
        var = SECRETS_DIR_VAR
    )]
    SecretsDirMissing,
    /// The service account's password or the CA certificates could not be read; the error names
    /// the secret, never its contents or the folder.
    #[error(transparent)]
    Secret(SecretError),
    /// The tenant's sign-in provider is not a directory, or it has none.
    #[error("the tenant {0:?} has no sign-in directory; set one with `sign-in-directory set`")]
    NoDirectory(String),
    /// `sign-in-directory check --user` or `sign-in-link open --directory-user` with
    /// a name sign-in refuses before it asks any directory.
    #[error(
        "the directory user name is not one anybody can sign in with: it is empty, too long (at most 140 \
         characters after a `DOMAIN\\`, 256 in all) or holds a control character"
    )]
    DirectoryUserName,
    /// `sign-in-link open --directory-user` for a name the directory has no one usable entry for,
    /// or no server answered.
    #[error(
        "the directory account was not found, so linking was not opened; run `sign-in-directory \
         check --user` with the same name to see why"
    )]
    DirectoryAccountNotFound,
    /// `sign-in-link open --directory-user` while somebody changed the tenant's directory.
    #[error(
        "the tenant's directory was changed meanwhile, so linking was not opened; run it again"
    )]
    DirectoryChanged,
    /// `sign-in-link open --directory-user` with an account that could not become the user's.
    #[error(
        "the directory account does not go with this user, so linking was not opened: its mail \
         is not the user's email, or it is linked to another user; run `sign-in-directory check \
         --user` with the same name to see which"
    )]
    DirectoryAccountMismatch,
    /// The stored settings name a directory kind or a security this program does not know.
    #[error(
        "the stored directory settings name a kind or security this program does not know; is \
         the program older than the database?"
    )]
    DirectoryUnknown,
    /// A result or the usage could not be written to standard output.
    #[error("standard output could not be written")]
    Output(#[source] std::io::Error),
    /// A database step failed.
    #[error("the database failed while {action}")]
    Database {
        /// What the program was doing.
        action: &'static str,
        /// Why.
        #[source]
        source: sqlx::Error,
    },
}

impl AdminError {
    /// A database failure while doing `action`.
    pub fn database(action: &'static str) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database { action, source }
    }

    /// The exit code this failure gives.
    pub fn exit(&self) -> Exit {
        match self {
            Self::Usage(_) => Exit::Usage,
            Self::TenantExists(_) | Self::UserExists(_) => Exit::AlreadyExists,
            _ => Exit::Failure,
        }
    }
}

impl From<TlsCheckError> for AdminError {
    fn from(error: TlsCheckError) -> Self {
        match error {
            TlsCheckError::InvalidUrl => Self::DatabaseUrlInvalid,
            TlsCheckError::WithoutTls(endpoint) => Self::DatabaseUrlWithoutTls(endpoint),
        }
    }
}

impl From<MigrateError> for AdminError {
    fn from(error: MigrateError) -> Self {
        match error {
            MigrateError::VersionMismatch(version) => Self::MigrationModified { version },
            MigrateError::VersionMissing(version) => Self::MigrationUnknown { version },
            MigrateError::Dirty(version) => Self::MigrationFailed { version },
            MigrateError::ExecuteMigration(source, version) => {
                Self::MigrationNotApplied { version, source }
            }
            other => Self::Migrate(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_migration_is_named_by_its_version() {
        let error = AdminError::from(MigrateError::VersionMismatch(20_261_210_100_000));
        assert!(matches!(error, AdminError::MigrationModified { version: 20_261_210_100_000 }));
        assert!(error.to_string().contains("20261210100000"));
        assert_eq!(error.exit(), Exit::Failure);
    }

    #[test]
    fn duplicates_have_their_own_exit_code() {
        let tenant = AdminError::TenantExists("Acme".to_owned());
        assert_eq!(tenant.exit(), Exit::AlreadyExists);
        assert_eq!(AdminError::UserExists("a@b.c".to_owned()).exit(), Exit::AlreadyExists);
        assert_eq!(AdminError::from(UsageError::MissingCommand).exit(), Exit::Usage);
    }

    #[test]
    fn a_counter_moved_back_is_refused_saying_what_it_gave_out() {
        let error = AdminError::SeriesBelowUsed {
            prefix: "SINV-2026-".to_owned(),
            last_given: 41,
            asked: 30,
        };
        assert_eq!(
            error.to_string(),
            "the counter of the prefix \"SINV-2026-\" has given out every number up to 41, so the \
             next can't be 30: a counter never moves back to a number already used; nothing \
             changed"
        );
        assert_eq!(error.exit(), Exit::Failure);
    }

    #[test]
    fn the_url_errors_name_the_variable_only() {
        assert_eq!(
            AdminError::DatabaseUrlInvalid.to_string(),
            "ERPCRAFT_ADMIN_DATABASE_URL is not a valid Postgres URL"
        );
        assert_eq!(
            AdminError::DatabaseUrlMissing.to_string(),
            "ERPCRAFT_ADMIN_DATABASE_URL is not set"
        );
    }

    #[test]
    fn the_tls_refusal_names_the_variable_and_the_source_not_a_value() {
        let endpoint = RemoteEndpoint::EnvironmentHostAddress;
        let error = AdminError::from(TlsCheckError::WithoutTls(endpoint));
        assert!(matches!(error, AdminError::DatabaseUrlWithoutTls(_)));
        let text = error.to_string();
        assert!(text.starts_with("ERPCRAFT_ADMIN_DATABASE_URL reaches"), "{text}");
        assert!(text.contains("PGHOSTADDR") && text.contains("sslmode=verify-full"), "{text}");
        assert_eq!(error.exit(), Exit::Failure);
        let invalid = AdminError::from(TlsCheckError::InvalidUrl);
        assert!(matches!(invalid, AdminError::DatabaseUrlInvalid));
    }
}
