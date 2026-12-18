// SPDX-License-Identifier: AGPL-3.0-only
//! `sign-in-provider`, `sign-in-directory`, `password-sign-in`, `local-admin`, `sign-in-link` and
//! `two-factor-sign-in`: how a tenant's users sign in through their organisation's provider or
//! directory, who may still use a password, and whom two-factor sign-in is required of.

mod check_lines;
mod directory;
mod directory_user;
mod link;
mod local_admin;
mod provider;
mod report;
mod shared;
mod two_factor_rule;

pub use directory::{DirectoryCheck, check_directory, set_directory};
pub use directory_user::{AccountLink, TenantUser};
pub use link::{OpenedLinks, open_links, remove_link};
pub use local_admin::{add_local_admin, list_local_admins, remove_local_admin};
pub use provider::{remove_provider, set_password_sign_in, set_provider, show_provider};
pub(crate) use report::run;
pub use two_factor_rule::{set_two_factor_rule, show_two_factor_rule};
