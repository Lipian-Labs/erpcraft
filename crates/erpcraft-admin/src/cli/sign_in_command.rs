// SPDX-License-Identifier: AGPL-3.0-only
//! What the commands about how a tenant's users sign in ask for, once read.

use super::command::UserRef;

/// How many days linking stays open when `--days` is not given.
pub const DEFAULT_LINK_DAYS: u32 = 7;

/// The most days `--days` takes.
pub const MAX_LINK_DAYS: u32 = 90;

/// One command about how a tenant's users sign in. None takes the provider's client secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInCommand {
    /// `sign-in-provider set ...`.
    SetProvider(ProviderRequest),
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
    /// `sign-in-link open --tenant <name> (--email <email> | --all) [--days <days>]`.
    OpenLink(OpenLinkRequest),
    /// `sign-in-link remove --tenant <name> --email <email>`.
    RemoveLink(UserRef),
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

/// `sign-in-link open`'s options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenLinkRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The one user's email, as typed, or `None` for `--all`: every enabled user with no link.
    pub email: Option<String>,
    /// How many days linking stays open, from 1 to [`MAX_LINK_DAYS`].
    pub days: u32,
}
