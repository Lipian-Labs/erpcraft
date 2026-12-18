// SPDX-License-Identifier: AGPL-3.0-only
//! What a user, or anything standing in for one, can do: the [`Action`]s screens offer, the
//! [`Command`]s that carry them, and why a command is refused.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The actions screens offer. A screen lists the ones it has in
/// [`Snapshot::actions`](crate::Snapshot::actions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Send the sign-in form.
    SignIn,
    /// End the session and go to the sign-in form.
    SignOut,
    /// Go to the screen before this one.
    Back,
    /// Load the screen's data again.
    Reload,
    /// Load the next page of a list.
    LoadMore,
    /// Open an empty form for a new record of the list's record type.
    New,
    /// Save the form: create the record, or write its changes.
    Save,
    /// Drop the form's unsaved changes. On the two-factor screen, labelled "I have saved them":
    /// leave the recovery codes shown once, which are then dropped.
    Discard,
    /// Delete the form's record.
    Delete,
    /// Send again a save or delete whose outcome is not known
    /// ([`Failure::OutcomeUnknown`](crate::Failure::OutcomeUnknown)): the same request, marked
    /// as a repeat of the first attempt ([`Effect::retry_of`](crate::Effect::retry_of)).
    Retry,
    /// Sign in through the tenant's provider, in the system browser. Its label names the
    /// provider ("Sign in with Contoso").
    SignInWithProvider,
    /// Stop waiting for the browser: the sign-in through the provider is given up. At the
    /// sign-in form's code step, back to its three fields; on the two-factor screen, give up a
    /// set-up waiting for the app's first code.
    Cancel,
    /// Sign in with the tenant's LDAP directory, with the form's user name and password; no
    /// browser. Its label names the directory ("Sign in with Contoso"). Enter on the sign-in
    /// form does this action when the form offers it enabled.
    SignInWithDirectory,
    /// On Home: open the two-factor screen ("Two-factor sign-in").
    TwoFactor,
    /// Start setting two-factor sign-in up, with the password field when there is one.
    SetUpTwoFactor,
    /// Turn two-factor sign-in on with the authenticator app's first code.
    ConfirmTwoFactor,
    /// Get ten new recovery codes with a code; the old ones stop working.
    NewRecoveryCodes,
    /// Turn two-factor sign-in off with a code.
    TurnOffTwoFactor,
}

/// What a user, or anything standing in for one, can do.
///
/// `Debug` never prints a [`Command::SetField`]'s value, which may be a password. The serde
/// form does hold it: a host must not log the serialized commands of the sign-in screen.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Command {
    /// Put `value` into the field `name` of the open screen. On a shown field the user may
    /// change, the value is kept as sent, whatever it is, and the field's `error` says if its
    /// type does not take it.
    SetField {
        /// The field.
        name: String,
        /// The new value, in the field's JSON form.
        value: Value,
    },
    /// Do `action`.
    Invoke {
        /// The action; it must be listed and enabled in the snapshot.
        action: Action,
    },
    /// Open the row `key` of the screen's table.
    OpenRow {
        /// The row's key.
        key: String,
    },
    /// The user left the field `name` (its input lost the focus). Leaving the sign-in form's
    /// tenant field asks which ways that tenant signs in; nothing else does anything yet. Never
    /// refused for a busy screen, and it never makes one busy.
    LeaveField {
        /// The field.
        name: String,
    },
}

impl std::fmt::Debug for Command {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SetField { name, value: _ } => {
                formatter.debug_struct("SetField").field("name", name).finish_non_exhaustive()
            }
            Self::Invoke { action } => {
                formatter.debug_struct("Invoke").field("action", action).finish()
            }
            Self::OpenRow { key } => formatter.debug_struct("OpenRow").field("key", key).finish(),
            Self::LeaveField { name } => {
                formatter.debug_struct("LeaveField").field("name", name).finish()
            }
        }
    }
}

/// Why a [`Command`] was not taken. Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    /// The open screen has no such field.
    #[error("this screen has no field `{0}`")]
    NoSuchField(String),
    /// The field may not be changed.
    #[error("the field `{0}` cannot be changed")]
    ReadOnly(String),
    /// The value is larger than any field holds: more than 64 KiB (counted over every string,
    /// key and element in it) or more than 32 levels of arrays and objects. It is refused before
    /// any other check, without being stored, and taken apart without recursion. JSON parsed by
    /// serde_json is at most 128 levels deep; a deeper value can only come from a host that builds
    /// `Value`s itself.
    #[error("the value for the field `{0}` is too large")]
    TooLarge(String),
    /// The open screen does not offer the action, or it is not enabled now.
    #[error("that action is not available now")]
    NotAvailable(Action),
    /// The screen's table has no such row, or the screen has no table.
    #[error("this screen has no row `{0}`")]
    NoSuchRow(String),
    /// A request is out; the screen takes nothing until it comes back.
    #[error("the screen is busy")]
    Busy,
}
