// SPDX-License-Identifier: AGPL-3.0-only
//! What the command line asks for, once read.

use super::series_command::SeriesCommand;
use super::sign_in_command::SignInCommand;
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
    /// `user reset-two-factor --tenant <name> --email <email>`.
    UserResetTwoFactor(UserRef),
    /// `agent-key ...`.
    AgentKey(AgentKeyCommand),
    /// `sign-in-provider ...`, `password-sign-in ...`, `local-admin ...` and `sign-in-link ...`.
    SignIn(SignInCommand),
    /// `series list ...` and `series set ...`: the counters of a tenant's numbering series.
    Series(SeriesCommand),
}

/// What `agent-key` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentKeyCommand {
    /// `agent-key create --tenant <name> --email <email> --label <label> [--allow-writes]`.
    Create(NewAgentKeyRequest),
    /// `agent-key list --tenant <name>`.
    List {
        /// The tenant's name.
        tenant: String,
    },
    /// `agent-key revoke --tenant <name> --id <id>`.
    Revoke(AgentKeyRef),
}

/// `agent-key create`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAgentKeyRequest {
    /// The user the key acts as.
    pub user: UserRef,
    /// What people tell the key by, as typed.
    pub label: String,
    /// Whether the agent may change data: `--allow-writes` was given.
    pub may_write: bool,
}

/// An existing agent key, named by its tenant's name and its id, as `agent-key list` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentKeyRef {
    /// The tenant's name.
    pub tenant: String,
    /// The key's id, above 0.
    pub id: i64,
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
