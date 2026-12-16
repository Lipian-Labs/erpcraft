// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's LDAP directory (#103): a tenant's directory settings and
//! the steps of a sign-in (on [`crate::AuthService`]). Nothing here talks to a directory:
//! erpcraft-server does, with no transaction held, and hands over what the directory said.
//!
//! A directory is a tenant's provider of another kind (`crate::provider`): one per tenant, with
//! the same password rule, local administrators and account links, under the issuer `ldap:` and
//! its base DN in lower case. A sign-in has two steps around the server's question to the
//! directory: [`crate::AuthService::begin_directory_sign_in`] checks the limits and counts the
//! sign-in as under way, [`crate::AuthService::finish_directory_sign_in`] records what the
//! directory said and starts the session.

mod begin;
mod confirm;
mod finish;
mod name;
mod new_directory;
mod settings;
mod types;

pub use confirm::VerifiedDirectoryAccount;
pub(crate) use confirm::{LinkedAccount, linked_account};
pub use name::is_directory_user_name;
pub use new_directory::NewSignInDirectory;
pub use types::{
    BeginDirectorySignIn, DirectoryAttempt, DirectoryKind, DirectoryOutcome, DirectorySecurity,
    DirectorySession, DirectorySettings, RefreshStep,
};
