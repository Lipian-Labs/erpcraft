// SPDX-License-Identifier: AGPL-3.0-only
//! What the command line asks for, once read.

use crate::migrate::LockWait;

/// The role a new user gets when `--role` is not given.
pub const DEFAULT_ROLE: &str = "System Manager";

/// One run's command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `--help`: print the usage.
    Help,
    /// `--version`: print the program's version.
    Version,
    /// `migrate [--lock-timeout <seconds>]`: apply the migrations not applied yet.
    Migrate {
        /// How long to wait for another run's lock.
        lock_wait: LockWait,
    },
    /// `migrate --status`: list applied and pending migrations, changing nothing.
    MigrateStatus,
    /// `tenant create --name <name>`.
    TenantCreate {
        /// The new tenant's name, as typed.
        name: String,
    },
    /// `tenant list`.
    TenantList,
    /// `user create ...`.
    UserCreate(NewAdminUser),
    /// `user disable --tenant <name> --email <email>`.
    UserDisable(UserRef),
    /// `user enable --tenant <name> --email <email>`.
    UserEnable(UserRef),
    /// `user reset-password --tenant <name> --email <email>`.
    UserResetPassword(UserRef),
}

/// An existing user, named as `user create` names a new one: by the tenant's name and the email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRef {
    /// The tenant's name.
    pub tenant: String,
    /// The user's email, as typed.
    pub email: String,
}

/// `user create`'s options. The password is never among them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAdminUser {
    /// The tenant's name.
    pub tenant: String,
    /// The user's email, as typed.
    pub email: String,
    /// The name people see.
    pub full_name: String,
    /// The roles to give, by name, each once, in the order given ([`DEFAULT_ROLE`] if none was).
    pub roles: Vec<String>,
}
