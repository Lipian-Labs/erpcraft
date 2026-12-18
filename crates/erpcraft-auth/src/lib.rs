// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's users and sign-in (#60): a library the API server (#65) calls; it has no routes.
//!
//! - Pure parts, with no I/O: [`password`] (the policy, argon2id hashing), [`token`] (opaque
//!   tokens from the operating system's random source, stored only as SHA-256 hashes),
//!   [`limits`] (the account lockout and per-address rate limit as functions of counts and
//!   times), [`user`] (a new user's details and their checks) and [`clock`].
//! - [`AuthService`], over Postgres: create users and set their passwords, sign in (email,
//!   password and client address give an access token for 15 minutes and a refresh token for
//!   7 days), refresh (the refresh token is spent; spending it twice revokes its session),
//!   authenticate an access token, sign out, disable a user (revoking their sessions), and
//!   create, revoke and authenticate API keys and agent keys (what an AI agent signs in with at
//!   the MCP endpoint: a kind of its own, read-only unless made with writing allowed, made and
//!   revoked only by the tables' owner).
//! - Signing in through an organisation's OpenID Connect provider (#102, `provider`): a tenant's
//!   settings, its local administrators, the links between accounts and users, and the steps of a
//!   sign-in. What talks to the provider is erpcraft-server.
//! - Signing in through an organisation's LDAP directory (#103, `directory`): a tenant's provider
//!   may be a directory instead, whose settings are kept beside the provider's; a sign-in checks
//!   the limits and counts as under way while erpcraft-server asks the directory, then starts a
//!   session as a provider's does. A refresh of such a session stops for the server to ask the
//!   directory whether the account is still there.
//! - Two-factor sign-in (part of #23, `two_factor`): a user may turn on a code from an
//!   authenticator app, with ten recovery codes; a password or a directory's password then starts
//!   no session without one. The secret is derived from a key the servers keep
//!   ([`TwoFactorKey`]) and never stored. A tenant may require it of its administrators or of
//!   everyone ([`TwoFactorRule`]): a person it covers whose factor is off may then use a session
//!   for nothing but turning it on ([`AuthenticatedSession`]), and may not turn it off.
//!
//! Every call names the tenant, and tokens are looked up by `(tenant_id, hash)`, so another
//! tenant's token is refused as unknown. Behind that, Postgres's row-level security (#21) shows a
//! transaction only the rows of the tenant it set: every query here runs in a transaction that
//! set it first ([`set_tenant`], [`begin_for_tenant`]), and the methods that take the caller's
//! connection or transaction (`*_on`) rely on the caller having set it. The tables, and the grants that keep the application
//! role away from password hashes, are in `erpcraft-db`'s
//! `migrations/20261213100000_users_and_sign_in.sql`, and the agent keys' in
//! `migrations/20261224090000_agent_keys.sql`, the providers' in
//! `migrations/20261225090000_sign_in_providers.sql`, and the directories' in
//! `migrations/20261226090000_sign_in_directories.sql`. Passwords, hashes and tokens never appear
//! in `Debug` output or error messages, and a wrong email, a wrong password and a disabled user
//! all read "invalid credentials".

pub mod clock;
mod error;
mod ids;
pub mod limits;
pub mod password;
pub mod token;
pub mod user;

mod agent_key;
mod api_key;
mod directory;
mod provider;
mod service;
mod session;
mod sign_in;
mod tenant_scope;
mod two_factor;

pub use agent_key::{AgentKey, AgentKeyOptions, NewAgentKey, RevokedAgentKey, StoredAgentKey};
pub use api_key::NewApiKey;
pub use directory::{
    BeginDirectorySignIn, DirectoryAttempt, DirectoryKind, DirectoryOutcome, DirectorySecurity,
    DirectorySession, DirectorySettings, NewSignInDirectory, RefreshStep, VerifiedDirectoryAccount,
    is_directory_user_name,
};
pub use error::{AuthError, CredentialRefusal, TokenRefusal};
pub use ids::{AgentKeyId, ApiKeyId, Principal, TenantId, UserId};
pub use provider::{
    AccountAt, BeginProviderSignIn, FinishProvider, LocalAdministrator, MAX_LINK_WINDOW,
    NewSignInProvider, PendingProviderSignIn, ProviderChange, ProviderFieldError, ProviderIdentity,
    ProviderKind, ProviderLinkRemoved, ProviderRemoved, ProviderSet, SignInProviderSettings,
    StartedProviderSignIn, SubjectClaim,
};
pub use service::AuthService;
pub use session::{AuthenticatedSession, SessionTokens};
pub use sign_in::{CurrentPassword, PasswordCheck, PendingRefusal, SignIn, VerifiedPassword};
pub use tenant_scope::{begin_for_tenant, set_tenant};
pub use two_factor::{
    BeginTwoFactor, RecoveryCodes, SecondFactor, SetupProof, TwoFactorKey, TwoFactorKeyError,
    TwoFactorRule, TwoFactorSetup, TwoFactorStatus, UseTwoFactor, two_factor_code,
};
