// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen's texts: what each state says, and what happened and what to do next
//! after a refusal or a lost answer.

use crate::TwoFactorStatus;

/// The two-factor screen's title.
pub(in super::super) const TWO_FACTOR_TITLE: &str = "Two-factor sign-in";
/// The label of the action that leaves the recovery codes (`Action::Discard` on this screen).
pub(in super::super) const CODES_SAVED: &str = "I have saved them";
/// The password field when the set-up asks for the directory's password.
pub(in super::super) const DIRECTORY_PASSWORD_LABEL: &str = "Directory password";
/// The read-only field with the secret, for typing into the authenticator app.
pub(in super::super) const SECRET_LABEL: &str = "Key for your authenticator app";
/// The read-only field with the secret's `otpauth://` address.
pub(in super::super) const OTPAUTH_LABEL: &str = "Address for your authenticator app";
/// The read-only field with the recovery codes.
pub(in super::super) const RECOVERY_CODES_LABEL: &str = "Recovery codes";

/// Off, for a person who signs in with ERPCraft's own password.
pub(in super::super) const OFF_WITH_PASSWORD: &str = "Two-factor sign-in is off. Turn it on and signing in will also ask for a code from an authenticator app on your phone, so a stolen password is not enough. Enter your password and choose Set up.";
/// Off, and a set-up asks for the directory's password.
pub(in super::super) const OFF_WITH_DIRECTORY: &str = "Two-factor sign-in is off. Turn it on and signing in will also ask for a code from an authenticator app on your phone, so a stolen password is not enough. Enter your directory password and choose Set up.";
/// Off, and a set-up asks for no password (the person signs in through the browser).
pub(in super::super) const OFF_WITH_BROWSER: &str = "Two-factor sign-in is off. Turn it on and signing in with a password will also ask for a code from an authenticator app on your phone. Choose Set up.";
/// Off, and a set-up asks for the directory's password, but the person did not sign in through
/// the directory, so the screen does not know their name there.
pub(in super::super) const OFF_DIRECTORY_SIGN_IN_FIRST: &str = "Two-factor sign-in is off. Setting it up needs your directory password and the user name you sign in to your directory with: sign out, sign in through your directory, and open this screen again.";
/// Off, and the server cannot set it up.
pub(in super::super) const OFF_UNAVAILABLE: &str = "Two-factor sign-in is off, and this server cannot set it up yet: an administrator must first give the server its two-factor key.";
/// Off and required by the organisation, for a person who signs in with ERPCraft's own password.
pub(in super::super) const REQUIRED_OFF_WITH_PASSWORD: &str = "Your organisation requires two-factor sign-in, and nothing else can be done until it is on: signing in will then also ask for a code from an authenticator app on your phone. Enter your password and choose Set up.";
/// Off and required by the organisation, for a person who signs in through a directory.
pub(in super::super) const REQUIRED_OFF_WITH_DIRECTORY: &str = "Your organisation requires two-factor sign-in, and nothing else can be done until it is on: signing in will then also ask for a code from an authenticator app on your phone. Enter your directory password and choose Set up.";
/// Off and required by the organisation, for a person who signed in through the browser.
pub(in super::super) const REQUIRED_OFF_WITH_BROWSER: &str = "Your organisation requires two-factor sign-in, and nothing else can be done until it is on: signing in with a password will then also ask for a code from an authenticator app on your phone. Choose Set up.";
/// Off and required by the organisation, and a set-up asks for the directory's password, but the
/// person did not sign in through the directory.
pub(in super::super) const REQUIRED_OFF_DIRECTORY_SIGN_IN_FIRST: &str = "Your organisation requires two-factor sign-in, and nothing else can be done until it is on. Setting it up needs your directory password and the user name you sign in to your directory with: sign out, sign in through your directory, and open this screen again.";
/// Off, required by the organisation, and the server cannot set it up.
pub(in super::super) const REQUIRED_OFF_UNAVAILABLE: &str = "Your organisation requires two-factor sign-in, and nothing else can be done until it is on, but this server cannot set it up yet. Ask your administrator: they must first give the server its two-factor key.";
/// A set-up begun: what to do with the key.
pub(in super::super) const SET_UP_BEGUN: &str = "Scan the QR code with your authenticator app, or type the key into it, or give the app the address below. Then enter the six-digit code the app shows and choose Turn on. Cancel gives the set-up up.";
/// The recovery codes, shown this once.
pub(in super::super) const CODES_SHOWN: &str = "Two-factor sign-in is on. These are your recovery codes, shown this once: each works once, in place of a code from your authenticator app, if you lose your phone. Keep them somewhere safe, such as a password manager, then choose I have saved them.";
/// The factor was turned off.
pub(in super::super) const TURNED_OFF: &str =
    "Two-factor sign-in is now off: signing in asks only for your password again.";

/// A set-up refused for a wrong password (`UNAUTHENTICATED`; the session is fine).
pub(in super::super) const PASSWORD_REFUSED: &str =
    "That password is wrong. Enter the password you sign in with and try again.";
/// A set-up refused for a wrong password, for a person who signed in through a directory, from a
/// server whose status did not say which password it wanted.
pub(in super::super) const DIRECTORY_PASSWORD_REFUSED: &str = "That password was refused. Enter your directory password, or your ERPCraft password if you have one, and try again.";
/// A set-up refused for a wrong directory password, the status having named the directory's.
pub(in super::super) const DIRECTORY_ONLY_PASSWORD_REFUSED: &str = "That directory password was refused. Enter the password you sign in to your directory with and try again.";
/// A set-up refused for want of the password (`VALIDATION_FAILED`).
pub(in super::super) const PASSWORD_MISSING: &str =
    "The server needs the password you sign in with to set this up. Enter it and try again.";
/// A set-up refused because the factor is already on (`CONFLICT`).
pub(in super::super) const ALREADY_ON: &str = "Two-factor sign-in is already on for your account.";
/// A set-up refused because the server has no two-factor key (`UNAVAILABLE`).
pub(in super::super) const UNAVAILABLE_SET_UP: &str = "This server cannot set up two-factor sign-in right now: an administrator must first give it its two-factor key.";
/// A confirm refused for a wrong or old code.
pub(in super::super) const CONFIRM_CODE_REFUSED: &str = "That code is wrong or too old. Enter the newest code your authenticator app shows and try again.";
/// A confirm refused because the set-up is too old or the factor already on (`CONFLICT`).
pub(in super::super) const SET_UP_CONFLICT: &str = "This set-up can no longer be finished: it was begun more than 15 minutes ago, or two-factor sign-in is already on. The screen now shows how things stand; if it is off, start a new set-up.";
/// A confirm refused because another set-up, begun elsewhere, replaced the one shown (`CONFLICT`
/// naming the set-up), and the factor is still off.
pub(in super::super) const SET_UP_REPLACED_OFF: &str = "This set-up was replaced by another one, begun elsewhere (in another window or on another device), so it can no longer be finished, and two-factor sign-in is still off. Start a new set-up here, and use only the key it shows.";
/// A confirm refused because another set-up replaced the one shown, and the factor is now on:
/// the other set-up was finished.
pub(in super::super) const SET_UP_REPLACED_ON: &str = "This set-up was replaced by another one, begun elsewhere (in another window or on another device), and two-factor sign-in is now on with that one. The key this screen showed does not work: use the entry in your authenticator app from the other set-up.";
/// A confirm refused because the server cannot check codes from an app (`UNAVAILABLE`).
pub(in super::super) const UNAVAILABLE_CONFIRM: &str = "This server cannot check codes from your authenticator app right now, so the set-up cannot be finished. Try again later.";
/// New codes or turning off refused because the factor is no longer on (`CONFLICT`).
pub(in super::super) const ALREADY_OFF: &str =
    "Two-factor sign-in is no longer on for your account. The screen now shows how things stand.";
/// Turning off refused (`CONFLICT`), and the status read after it says the organisation now
/// requires the factor, which is still on.
pub(in super::super) const TURN_OFF_REQUIRED: &str =
    "Two-factor sign-in stays on: your organisation now requires it, so it cannot be turned off.";
/// Turning off refused (`CONFLICT`), and the status read after it says the factor is still on and
/// not required.
pub(in super::super) const TURN_OFF_CONFLICT_ON: &str = "Two-factor sign-in could not be turned off and is still on. The screen now shows how things stand; to try again, enter a fresh code and choose Turn off.";
/// New codes or turning off refused because the server cannot check codes from an app.
pub(in super::super) const UNAVAILABLE_CODE: &str = "This server cannot check codes from your authenticator app right now. Use one of your recovery codes instead.";

/// A set-up whose answer was lost.
pub(in super::super) const SET_UP_UNKNOWN: &str = "The answer to the set-up was lost, so its key was not shown. Start the set-up again: a new one replaces it.";
/// A set-up whose answer was lost, and the factor is on now.
pub(in super::super) const SET_UP_UNKNOWN_ON: &str = "The answer to the set-up was lost, and two-factor sign-in is now on for your account: it was turned on somewhere else meanwhile.";
/// New recovery codes whose answer was lost, and the factor is off now.
pub(in super::super) const NEW_CODES_UNKNOWN_OFF: &str = "The answer was lost, and two-factor sign-in is now off for your account, so there are no recovery codes to get.";
/// The factor was turned off, and is on again by the time the status was read.
pub(in super::super) const TURNED_ON_AGAIN: &str = "Two-factor sign-in was turned off, and is on again: it was set up again somewhere else meanwhile.";
/// A confirm whose answer was lost, and the factor is on now.
pub(in super::super) const CONFIRM_UNKNOWN_ON: &str = "Two-factor sign-in is now on, but the answer was lost, so your recovery codes were not shown. Get new ones now: enter a fresh code from your authenticator app and choose New recovery codes.";
/// A confirm whose answer was lost, the factor still off, and the set-up still shown.
pub(in super::super) const CONFIRM_UNKNOWN_OFF: &str = "The answer was lost, and two-factor sign-in is still off. Enter a fresh code from your authenticator app and choose Turn on again.";
/// A confirm whose answer was lost, the factor still off, and the key no longer shown.
pub(in super::super) const CONFIRM_UNKNOWN_RESTART: &str =
    "The answer was lost, and two-factor sign-in is still off. Start the set-up again.";
/// New recovery codes whose answer was lost.
pub(in super::super) const NEW_CODES_UNKNOWN: &str = "The answer was lost, so your new recovery codes were not shown, and your old ones may no longer work. Get new ones again: enter a fresh code from your authenticator app and choose New recovery codes.";
/// Turning off whose answer was lost.
pub(in super::super) const TURN_OFF_UNKNOWN: &str = "The answer was lost. The screen now shows whether two-factor sign-in is on or off; if it is still on, enter a fresh code and choose Turn off again.";

/// On: the first sentence, before the count of recovery codes.
const ON: &str = "Two-factor sign-in is on.";
/// On and required by the organisation: the first sentence.
const ON_REQUIRED: &str =
    "Two-factor sign-in is on, and your organisation requires it, so it cannot be turned off.";
/// On, with no recovery codes left.
const NO_CODES_LEFT: &str =
    "You have no recovery codes left: get new ones now, or losing your phone will lock you out.";
/// On, with few recovery codes left.
const FEW_CODES_LEFT: &str = "That is few: get new ones soon.";
/// On, and the server cannot check codes from the app now.
const APP_CODES_UNCHECKED: &str = "This server cannot check codes from your authenticator app right now: use a recovery code instead.";
/// On: how to get new codes or turn it off.
const ON_NEXT: &str = "To get new recovery codes or turn two-factor sign-in off, enter a code from your authenticator app or a recovery code, then choose.";
/// On and required: how to get new codes (turning it off is not offered).
const ON_REQUIRED_NEXT: &str = "To get new recovery codes, enter a code from your authenticator app or a recovery code, then choose New recovery codes.";

/// What the screen says while the factor is on: whether the organisation requires it, the
/// recovery codes left (`few` when they are running out), whether codes from the app can be
/// checked, and what to do next.
pub(in super::super) fn on_notice(status: TwoFactorStatus, few: bool) -> String {
    let left = status.recovery_codes_left;
    let (opening, next) =
        if status.is_required { (ON_REQUIRED, ON_REQUIRED_NEXT) } else { (ON, ON_NEXT) };
    let count = match left {
        0 => NO_CODES_LEFT.to_owned(),
        1 => "You have 1 recovery code left.".to_owned(),
        _ => format!("You have {left} recovery codes left."),
    };
    let mut parts = vec![opening.to_owned(), count];
    if few && left > 0 {
        parts.push(FEW_CODES_LEFT.to_owned());
    }
    if !status.is_available {
        parts.push(APP_CODES_UNCHECKED.to_owned());
    }
    parts.push(next.to_owned());
    parts.join(" ")
}
