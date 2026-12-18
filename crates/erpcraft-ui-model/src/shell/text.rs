// SPDX-License-Identifier: AGPL-3.0-only
//! Every text the screens show that does not come from the server or a record type, in one
//! place, so a translation later has one file to replace (the two-factor screen's are in
//! `text/two_factor.rs`, re-exported here).

mod two_factor;

use erpcraft_api::ErrorCode;

use crate::{Action, ProviderSignInError};

use super::value_check::Issue;

pub(super) use two_factor::*;

/// The sign-in form's title.
pub(super) const SIGN_IN_TITLE: &str = "Sign in";
/// The home screen's title.
pub(super) const HOME_TITLE: &str = "Record types";
/// The sign-in form's tenant field.
pub(super) const TENANT_LABEL: &str = "Tenant";
/// The sign-in form's email field.
pub(super) const EMAIL_LABEL: &str = "Email";
/// The sign-in form's email field when the tenant signs in with a directory, which takes the
/// directory's user name too.
pub(super) const EMAIL_OR_USER_NAME_LABEL: &str = "Email or user name";
/// The sign-in form's password field.
pub(super) const PASSWORD_LABEL: &str = "Password";
/// The home table's first column: a record type's label.
pub(super) const RECORD_TYPE_COLUMN: &str = "Record type";
/// The home table's second column: a record type's name.
pub(super) const NAME_COLUMN: &str = "Name";
/// The prefix of a new record's form title (`New Company`).
pub(super) const NEW_PREFIX: &str = "New";

/// A request that got no answer.
pub(super) const UNREACHABLE: &str =
    "The server could not be reached. Check the connection and try again.";
/// An answer of the wrong kind.
pub(super) const UNEXPECTED: &str = "The server's answer could not be understood. Try again.";
/// The session ended under the user.
pub(super) const SESSION_ENDED: &str = "Your session has ended. Sign in again.";
/// A form was saved.
pub(super) const SAVED: &str = "Saved.";
/// A form's record was deleted by the user.
pub(super) const DELETED: &str = "Deleted.";
/// An edited form's record was changed by someone else, and the form has no version to check a
/// save against (the server sent none): saving writes the changed fields over the other change.
pub(super) const CHANGED_ON_SERVER: &str = "This record was changed on the server. Save to write your changes over it, or Discard to load the new version.";
/// An edited form's record was changed by someone else; saves state the version, so the server
/// refuses one made on the old version and the form then loads the new one under the drafts.
pub(super) const CHANGED_ON_SERVER_CHECKED: &str = "This record was changed on the server. Your changes are kept: saving will load the new version under them first, and Discard drops them.";
/// A save was refused because the record changed since it was read (`PRECONDITION_FAILED`).
pub(super) const SAVE_CONFLICT: &str = "Someone else changed this record since it was loaded, so your changes were not saved. It is being loaded again with your changes kept on top: check them and save again.";
/// A delete was refused because the record changed since it was read.
pub(super) const DELETE_CONFLICT: &str = "Someone else changed this record since it was loaded, so it was not deleted. It is being loaded again: delete it again if you still want to.";
/// A save or delete was sent and its answer was lost.
pub(super) const OUTCOME_UNKNOWN: &str = "It is not known whether the change was saved: the answer was lost. Try again to send the same change (it is not applied twice), or Reload to see the record as it is.";
/// A delete was sent and its answer was lost.
pub(super) const OUTCOME_UNKNOWN_DELETE: &str = "It is not known whether the record was deleted: the answer was lost. Try again to send the same delete (it is not applied twice), or Reload to see whether it is still there.";
/// A new record's create was sent and its answer was lost: there is nothing to read here.
pub(super) const OUTCOME_UNKNOWN_NEW: &str = "It is not known whether the record was created: the answer was lost. Try again to send the same record (it is not created twice), or go Back to the list to see whether it is there. Discard empties this form and gives the change up.";
/// A write whose outcome is not known can no longer be sent again safely.
pub(super) const CANNOT_RETRY: &str = "It is not known whether the change was made, and it can no longer be sent again safely. Reload to check whether it is there, and make it again if it is not.";
/// A new record's create whose outcome is not known can no longer be sent again safely.
pub(super) const CANNOT_RETRY_NEW: &str = "It is not known whether the record was created, and it can no longer be sent again safely. Go Back to the list to check whether it is there, and create it again if it is not.";
/// A retry of a write could not be sent; the first attempt's outcome is still not known.
pub(super) const RETRY_NOT_SENT: &str = "The change could not be sent again, and it is still not known whether it was saved. Check the connection and try again.";
/// Sign-out could not be confirmed by the server.
pub(super) const SIGN_OUT_UNCONFIRMED: &str = "You are signed out here. The server could not confirm that the session ended; it ends by itself when it expires.";
/// An edited single record's form was changed by someone else: it is written whole, so saving
/// would undo the other change; it must be loaded again first.
pub(super) const SINGLE_CHANGED_ON_SERVER: &str = "This record was changed on the server. Discard to load the new version, then make your changes again.";
/// An open form's record was deleted by someone else.
pub(super) const DELETED_ON_SERVER: &str = "This record was deleted on the server.";

/// The browser was opened for a sign-in through the provider, and the form waits for it.
pub(super) const PROVIDER_WAITING: &str = "Your browser has opened your organisation's sign-in page. Sign in there, then come back to this window. Cancel stops waiting.";
/// The system browser could not be opened for a sign-in through the provider.
pub(super) const BROWSER_NOT_OPENED: &str = "Your browser could not be opened. Check that a web browser is installed and set as the default, then try again.";
/// The password action's label when the tenant also has a provider, to tell the two apart.
pub(super) const SIGN_IN_WITH_PASSWORD: &str = "Sign in with password";
/// The code field of a two-factor sign-in.
pub(super) const CODE_LABEL: &str = "Code from your authenticator app, or a recovery code";
/// The label of the action that sends the code.
pub(super) const CONTINUE: &str = "Continue";
/// The server asked for a code: what the form wants now.
pub(super) const CODE_WANTED: &str = "Your password is right, and your account also asks for a code. Enter the code your authenticator app shows now, or one of your recovery codes, then choose Continue.";
/// The code was refused: wrong, already used or too old.
pub(super) const CODE_REFUSED: &str = "That code is wrong, already used or too old. Enter the newest code from your authenticator app and try again; an unused recovery code works too.";
/// The first part of the provider action's label, before the provider's name.
const SIGN_IN_WITH: &str = "Sign in with";

/// The provider action's label: "Sign in with" and the provider's name.
pub(super) fn sign_in_with(provider: &str) -> String {
    format!("{SIGN_IN_WITH} {provider}")
}

/// What the form says when the browser came back without a code, and what to do next.
pub(super) fn provider_error(error: ProviderSignInError) -> &'static str {
    match error {
        ProviderSignInError::Refused => {
            "Your organisation's sign-in page did not let you in. Try again, and ask your administrator if it keeps refusing."
        }
        ProviderSignInError::NotLinked => {
            "You signed in at your organisation, but that account is not linked to a user here. Ask an administrator to link your account, then sign in again."
        }
        ProviderSignInError::Expired => {
            "The sign-in took too long and was given up. Start it again."
        }
        ProviderSignInError::Unavailable => {
            "Your organisation's sign-in service could not be reached or did not answer as it should. Try again later; a local administrator can still sign in with a password."
        }
    }
}

/// What the form says when the server refused a sign-in with the directory, by the refusal's
/// code; `None` for a code with no text of its own here, whose message the server's is.
pub(super) fn directory_error(code: ErrorCode) -> Option<&'static str> {
    Some(match code {
        ErrorCode::Unauthenticated => {
            "The user name or password is wrong, or the account may not sign in now. Check them and try again."
        }
        ErrorCode::Forbidden => {
            "Your directory account and password are right, but the account is not linked to a user here. Ask an administrator to link your account, then sign in again."
        }
        ErrorCode::RateLimited => {
            "Too many sign-in attempts. Wait a few minutes before trying again: each wrong password also counts towards your directory's own lock-out."
        }
        ErrorCode::Unavailable => {
            "Your organisation's directory could not be reached or did not answer as it should. Try again later; a local administrator can still sign in with a password."
        }
        ErrorCode::NotFound => {
            "This tenant no longer signs in with a directory. Sign in with a password, or ask an administrator."
        }
        _ => return None,
    })
}

/// An action's label, as a button shows it.
pub(super) fn action_label(action: Action) -> &'static str {
    match action {
        Action::SignIn => "Sign in",
        Action::SignOut => "Sign out",
        Action::Back => "Back",
        Action::Reload => "Reload",
        Action::LoadMore => "Load more",
        Action::New => "New",
        Action::Save => "Save",
        Action::Discard => "Discard",
        Action::Delete => "Delete",
        Action::Retry => "Try again",
        Action::SignInWithProvider => "Sign in with your organisation",
        Action::Cancel => "Cancel",
        Action::SignInWithDirectory => "Sign in with your directory",
        Action::TwoFactor => "Two-factor sign-in",
        Action::SetUpTwoFactor => "Set up",
        Action::ConfirmTwoFactor => "Turn on",
        Action::NewRecoveryCodes => "New recovery codes",
        Action::TurnOffTwoFactor => "Turn off",
    }
}

/// The password field's error when a directory's limit, which is in bytes, is passed.
pub(super) const PASSWORD_TOO_MANY_BYTES: &str =
    "This password is too long for a directory sign-in.";

/// Why a field's type does not take what it holds, as the field's error shows it.
pub(super) fn issue_text(issue: Issue) -> String {
    match issue {
        Issue::NotText => "Enter text.".to_owned(),
        Issue::TooLong(max_length) => format!("Enter at most {max_length} characters."),
        Issue::NotWholeNumber => "Enter a whole number.".to_owned(),
        Issue::NotAmount => {
            "Enter the amount in minor units: digits only, with a minus sign if it is negative."
                .to_owned()
        }
        Issue::NotDate => "Enter a date as YYYY-MM-DD.".to_owned(),
        Issue::NotYesNo => "Choose yes or no.".to_owned(),
        Issue::NotAnOption => "Choose one of the options.".to_owned(),
        Issue::NotEditable => "This field cannot be changed here.".to_owned(),
    }
}
