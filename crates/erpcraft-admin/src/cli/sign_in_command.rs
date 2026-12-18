// SPDX-License-Identifier: AGPL-3.0-only
//! What the commands about how a tenant's users sign in ask for, once read.

use erpcraft_auth::TwoFactorRule;
use erpcraft_directory::{DirectoryKind, Security};

use super::command::UserRef;

/// How many days linking stays open when `--days` is not given.
pub const DEFAULT_LINK_DAYS: u32 = 7;

/// The most days `--days` takes.
pub const MAX_LINK_DAYS: u32 = 90;

/// One command about how a tenant's users sign in. None takes a client secret or a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInCommand {
    /// `sign-in-provider set ...`.
    SetProvider(ProviderRequest),
    /// `sign-in-directory set ...`.
    SetDirectory(DirectoryRequest),
    /// `sign-in-directory check --tenant <name> [--user <user name>]`.
    CheckDirectory(CheckRequest),
    /// `sign-in-provider show --tenant <name>`.
    ShowProvider {
        /// The tenant's name.
        tenant: String,
    },
    /// `sign-in-provider remove --tenant <name>`.
    RemoveProvider {
        /// The tenant's name.
        tenant: String,
    },
    /// `password-sign-in off --tenant <name>` and `password-sign-in on --tenant <name>`.
    Passwords {
        /// The tenant's name.
        tenant: String,
        /// Whether everybody may use one (`on`), or only the local administrators (`off`).
        is_allowed: bool,
    },
    /// `local-admin add --tenant <name> --email <email>`.
    AddLocalAdmin(UserRef),
    /// `local-admin remove --tenant <name> --email <email>`.
    RemoveLocalAdmin(UserRef),
    /// `local-admin list --tenant <name>`.
    ListLocalAdmins {
        /// The tenant's name.
        tenant: String,
    },
    /// `sign-in-link open --tenant <name> (--email <email> [--directory-user <user name>] | --all)
    /// [--days <days>]`.
    OpenLink(OpenLinkRequest),
    /// `sign-in-link remove --tenant <name> --email <email>`.
    RemoveLink(UserRef),
    /// `two-factor-sign-in require --tenant <name> --for nobody|administrators|everyone`.
    RequireTwoFactor {
        /// The tenant's name.
        tenant: String,
        /// Whom it requires two-factor sign-in of.
        rule: TwoFactorRule,
    },
}

/// `sign-in-provider set`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The provider's issuer URL, as typed.
    pub issuer: String,
    /// ERPCraft's registration at the provider, as typed.
    pub client_id: String,
    /// The name the server looks the client secret up by, as typed.
    pub secret_name: String,
    /// What people call the provider, if it was given.
    pub label: Option<String>,
}

/// `sign-in-directory set`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryRequest {
    /// The tenant's name.
    pub tenant: String,
    /// Which directory server it is.
    pub kind: DirectoryKind,
    /// LDAPS, or StartTLS when `--start-tls` was given.
    pub security: Security,
    /// Each `--server`, as typed, in the order given.
    pub servers: Vec<String>,
    /// Where people are looked for, as typed.
    pub base_dn: String,
    /// The read-only service account, as typed.
    pub bind_dn: String,
    /// The name the server finds the service account's password by, as typed.
    pub secret_name: String,
    /// The name the server finds the directory's CA certificates by, if it was given.
    pub ca_name: Option<String>,
    /// What people call the directory, if it was given.
    pub label: Option<String>,
}

/// `sign-in-directory check`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The directory user name to look up, if one was given.
    pub user: Option<String>,
}

/// `sign-in-link open`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLinkRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The one user's email, as typed, or `None` for `--all`: every enabled user with no link.
    pub email: Option<String>,
    /// The user's name in the directory, if it was given: only that account may be linked.
    pub directory_user: Option<String>,
    /// How many days linking stays open, from 1 to [`MAX_LINK_DAYS`].
    pub days: u32,
}
