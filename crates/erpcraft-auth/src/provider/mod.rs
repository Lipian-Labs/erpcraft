// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's OpenID Connect provider (#102): a tenant's settings, who
//! may always use a password, which account at the provider is which user, and a sign-in's steps
//! (on [`crate::AuthService`]). Nothing here talks to a provider: erpcraft-server does, and hands
//! over what it verified. A tenant's provider may be a directory instead (#103,
//! `crate::directory`): its settings, links, password rule and local administrators are kept here
//! all the same.

mod accept;
mod field_error;
mod finish;
mod issuer;
mod links;
mod local_admins;
mod lock;
mod new_provider;
mod pending;
mod settings;
mod stored;
mod types;

pub use field_error::ProviderFieldError;
pub use links::{AccountAt, MAX_LINK_WINDOW, ProviderLinkRemoved};
pub use local_admins::LocalAdministrator;
pub(crate) use lock::{lock_provider, may_use_password};
pub use new_provider::NewSignInProvider;
pub(crate) use new_provider::{is_label, is_secret_name};
pub use settings::{ProviderChange, ProviderRemoved, ProviderSet};
pub(crate) use stored::{directory_issuer, read_settings_for_update};
pub use types::{
    BeginProviderSignIn, FinishProvider, PendingProviderSignIn, ProviderIdentity, ProviderKind,
    SignInProviderSettings, StartedProviderSignIn, SubjectClaim,
};
