// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, as one error type for the crate.
//!
//! Refusals are told apart for the caller (to log, and for tests), but what a client is shown is
//! the [`std::fmt::Display`] text, which never says more than it should:
//!
//! - a wrong email, a wrong password, a disabled user, a right password its tenant no longer takes
//!   and a name or password the tenant's directory refused all read "invalid credentials", so
//!   nobody can learn which emails or names have accounts ([`CredentialRefusal`] says which, for
//!   the log);
//! - every refused token reads "invalid or expired token" ([`TokenRefusal`] says why).
//!
//! No message holds a password, a hash, a token or an email.

use thiserror::Error;

use crate::clock::Timestamp;
use crate::password::PolicyViolation;
use crate::provider::ProviderFieldError;
use crate::user::UserFieldError;

/// Why a sign-in with credentials was refused. Every reason shows the client the same text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialRefusal {
    /// No user of the tenant has the email, or what was typed is not an email.
    UnknownEmail,
    /// The user exists but has no password set.
    NoPassword,
    /// The password is not the user's.
    WrongPassword,
    /// The password is right but the user is disabled.
    UserDisabled,
    /// The password is right, but the tenant lets only its local administrators use one, and the
    /// user is not one of them.
    PasswordSignInOff,
    /// The tenant's directory refused the name and password: no such name, a wrong password, or an
    /// account ended there. The server logs the directory's own reason.
    DirectoryRefused,
    /// The directory name typed is one no directory could have (empty, too long, a control
    /// character), so the directory was not asked.
    UnusableName,
}

/// Why a token, API key, agent key, or a provider sign-in's state or code was refused. Every
/// reason shows the client the same text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRefusal {
    /// Not a token of this kind, or no such token in this tenant (another tenant's token lands
    /// here: tokens are only looked up within the tenant asked about).
    Unknown,
    /// Past its expiry.
    Expired,
    /// Its session was signed out or ended, the API key or agent key was revoked, or the link or
    /// provider a one-time code was made under is gone.
    Revoked,
    /// A refresh token that was already exchanged: its whole session is now revoked.
    Reused,
    /// The user it belongs to is disabled.
    UserDisabled,
}

/// Every failure of the sign-in service.
#[derive(Debug, Error)]
pub enum AuthError {
    /// Wrong email, wrong password, disabled user, or a password where only a local administrator
    /// may use one: one text for all, so none can be told apart.
    #[error("invalid credentials")]
    InvalidCredentials(CredentialRefusal),
    /// Too many failed sign-ins for this email; sign-in is refused until `retry_at`.
    #[error("too many failed sign-ins for this account; try again later")]
    AccountLocked {
        /// When the account takes sign-ins again.
        retry_at: Timestamp,
    },
    /// Too many failed sign-ins from this address; sign-in is refused until `retry_at`.
    #[error("too many failed sign-ins from this address; try again later")]
    RateLimited {
        /// When the address may try again.
        retry_at: Timestamp,
    },
    /// The access token, refresh token, API key, agent key, or a provider sign-in's state or code
    /// was refused.
    #[error("invalid or expired token")]
    TokenRefused(TokenRefusal),
    /// A new password does not meet the policy.
    #[error("the password is not allowed: {0}")]
    WeakPassword(PolicyViolation),
    /// A new user's details are refused.
    #[error("the user's details are not valid: {0}")]
    InvalidUser(UserFieldError),
    /// An API key's label is empty after trimming, or longer than the field holds.
    #[error("the API key's label is empty or too long")]
    InvalidApiKeyLabel,
    /// An agent key's label is empty after trimming, longer than the field holds, or holds a
    /// control character.
    #[error(
        "the agent key's label is not valid: give 1 to 140 characters, with no line break, tab or \
         other control character"
    )]
    InvalidAgentKeyLabel,
    /// Another user of the tenant already has the email.
    #[error("another user already has this email")]
    EmailTaken,
    /// No such user, API key or agent key in the tenant.
    #[error("not found")]
    NotFound,
    /// A provider's setting is refused.
    #[error("the sign-in provider is not valid: {0}")]
    InvalidProvider(ProviderFieldError),
    /// A client began a sign-in through a provider with a challenge, state or port out of shape.
    #[error("the sign-in request is not valid")]
    InvalidProviderSignIn,
    /// The tenant has no sign-in provider, or no longer the one the sign-in was begun with.
    #[error("the tenant has no such sign-in provider")]
    NoSignInProvider,
    /// No user goes with the account at the provider: none is linked to it, and it may not be
    /// linked to one now.
    #[error("no user is linked to this account")]
    ProviderAccountNotLinked,
    /// The tenant's directory could not be asked, or is set up wrongly; nothing was recorded
    /// against the person.
    #[error("the directory could not be asked")]
    DirectoryUnavailable,
    /// The user is linked to an account at the provider already.
    #[error("the user is linked to an account at the provider already")]
    ProviderAccountLinked,
    /// Password sign-in is off, so the provider cannot be removed.
    #[error("password sign-in is off, so the sign-in provider cannot be removed")]
    PasswordSignInOff,
    /// The change would leave a tenant whose password sign-in is off without a local administrator
    /// who is enabled, has a password and is a System Manager.
    #[error(
        "password sign-in is off, or would be, and the tenant must keep a local administrator who \
         is enabled, has a password and has the System Manager role"
    )]
    LastLocalAdministrator,
    /// The password was right, and the user's two-factor sign-in is on: send the request again
    /// with a code. Said only once the password was right, so it reveals nothing to a guess.
    #[error("enter the code from your authenticator app, or one of your recovery codes")]
    SecondFactorRequired,
    /// The second factor's code is wrong, was used already, or is too old.
    #[error(
        "the code is not valid; enter the current code from your authenticator app, or an unused \
         recovery code"
    )]
    SecondFactorRefused,
    /// The server has no two-factor key, or not the one the user's factor was set up with, so a
    /// code from the app can't be checked; nothing was recorded against the person.
    #[error(
        "codes from an authenticator app can't be checked on this server now; use a recovery code \
         or ask an administrator"
    )]
    SecondFactorUnavailable,
    /// Two-factor sign-in is on already for the user.
    #[error("two-factor sign-in is on already; turn it off first to set it up again")]
    TwoFactorAlreadyOn,
    /// Two-factor sign-in is not on for the user.
    #[error("two-factor sign-in is not on")]
    TwoFactorNotOn,
    /// The user's organisation requires their two-factor sign-in, so it can't be turned off.
    #[error("your organisation requires two-factor sign-in, so it can't be turned off")]
    TwoFactorRequiredByTenant,
    /// A code was sent to confirm a set-up that was never begun.
    #[error("two-factor sign-in was not set up; begin the set-up first")]
    TwoFactorNotStarted,
    /// A confirm named a set-up that is not the pending one: another set-up replaced it, or none
    /// is pending. Nothing was spent.
    #[error("this two-factor set-up was replaced by another one; begin the set-up again")]
    TwoFactorSetupReplaced,
    /// The user has a password, and setting up two-factor sign-in needs it.
    #[error("enter your current password to set up two-factor sign-in")]
    CurrentPasswordRequired,
    /// The user signs in through the tenant's directory, and setting up two-factor sign-in needs
    /// the password of the account they are linked to, checked by the directory.
    #[error("enter your directory user name and password to set up two-factor sign-in")]
    DirectoryPasswordRequired,
    /// The clock is so far off that an expiry can't be computed.
    #[error("the time is out of range")]
    TimeOutOfRange,
    /// The database failed.
    #[error("database error")]
    Database(#[from] sqlx::Error),
    /// Hashing or reading a stored password hash failed.
    #[error("password hashing failed")]
    Hashing(#[source] argon2::password_hash::Error),
    /// The argon2 parameters were refused (they are constants, so this means a bad build).
    #[error("password hashing parameters refused")]
    HashingParameters(#[source] argon2::Error),
    /// The operating system's random source failed.
    #[error("the random source failed")]
    Random(#[source] getrandom::Error),
    /// The thread running a password hash stopped without an answer.
    #[error("background task failed")]
    Task(#[source] tokio::task::JoinError),
}
