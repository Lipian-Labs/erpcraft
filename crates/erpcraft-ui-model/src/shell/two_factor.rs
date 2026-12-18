// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen (#23): a signed-in person turns two-factor sign-in on, gets new recovery
//! codes and turns it off. Home opens it; Back returns to Home. The shell also opens it by itself
//! when a request is refused because the person's organisation requires the factor and theirs is
//! off (`shell/required.rs`).
//!
//! When the status says the organisation requires the factor (`is_required`), off it says that
//! nothing else can be done until it is on, and Back is not offered; on, Turn off is not offered,
//! since the server would refuse it.
//!
//! It reads the person's status as it opens. Off, and with a server that can set it up, it asks
//! for the password a set-up needs and starts one. The server decides which password from the
//! account, not from how the person came in, and the status says which (`setup_proof`): ERPCraft's
//! own ("Password"), the directory's ("Directory password", sent with the user name the directory
//! sign-in sent), or none. A server too old to say leaves the screen to guess from the way the
//! person signed in, as it did before: when that server asks for a password the screen did not
//! offer, the screen offers it and says so. The password moves into the request at once. The
//! set-up shows the secret for the authenticator app (grouped in fours) and its `otpauth://`
//! address, and the app's first code, sent with the set-up's id, turns the factor on and gives
//! the ten recovery codes, shown in that one state until the person says they saved them. A
//! set-up replaced meanwhile by one begun elsewhere is refused; the screen reads the status again
//! and says so. On, a code (from the app or a recovery code) gets new recovery codes or turns the
//! factor off.
//!
//! The secret and the recovery codes are in the snapshot while their state lasts, since the
//! snapshot is what is drawn, and are dropped the moment it is left: another state, Back, Sign
//! out, a session that ended. Neither, nor a code or the password, is ever in `Debug` output.
//!
//! None of the four changes is ever sent again by the screen. When one's outcome is not known
//! (`Failure::OutcomeUnknown`), the screen reads the status again and says what follows from it
//! (`answer.rs`). What the screen shows is in `view.rs`.

mod answer;
mod view;

use serde_json::Value;

use crate::{
    Action, CommandError, OneTimeCode, RecoveryCodeList, Request, SetUpProof, TwoFactorConfirm,
    TwoFactorSecret, TwoFactorSetupProof, TwoFactorStatus,
};

use super::entry::{CODE, Secret, filled_text, typed_code};
use super::screen::{Next, Screen};
use super::sign_in::{DIRECTORY_PASSWORD_MAX_LENGTH, PASSWORD, PASSWORD_MAX_LENGTH};
use super::status::{Ask, Purpose, Status};

/// How the signed-in person signed in, which decides what a set-up sends. Kept by the shell
/// from a successful sign-in until the session ends; it holds no password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SignInWay {
    /// With ERPCraft's own password: a set-up sends it.
    Password,
    /// Through the tenant's directory: a set-up sends the directory password and this user name.
    Directory {
        /// The user name (or email) the sign-in sent in the form's second field.
        user_name: String,
    },
    /// Through the browser, with the tenant's provider: a set-up sends neither.
    Browser,
}

/// What a set-up asks of the person now: the status's word, or, from a server that does not
/// say, the screen's guess from the way they signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// ERPCraft's own password.
    Password,
    /// The directory's password, with the user name the directory sign-in sent.
    Directory,
    /// The directory's password, but the person did not sign in through the directory, so the
    /// screen has no user name to send with it and cannot set the factor up.
    DirectoryWithoutName,
    /// Nothing.
    Nothing,
}

/// Where the screen stands.
#[derive(Debug)]
enum State {
    /// The status is being read (it is asked for as the screen opens, after Reload and after the
    /// recovery codes are left).
    Loading,
    /// The status could not be read; the notice says why, and Reload asks again.
    Failed,
    /// The factor is off.
    Off(TwoFactorStatus),
    /// A set-up was begun: the secret waits for the app's first code.
    SettingUp {
        /// The status the set-up began from, which Cancel goes back to.
        status: TwoFactorStatus,
        /// The secret, shown in the snapshot while this state lasts.
        secret: TwoFactorSecret,
    },
    /// The recovery codes, shown this once.
    Codes(RecoveryCodeList),
    /// The factor is on.
    On(TwoFactorStatus),
}

/// What the next status read is for, so its answer says what follows from a change refused or
/// whose answer was lost. Kept across a read that fails, until one succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    /// Say this, whatever the status (as an error).
    Say(&'static str),
    /// A set-up refused for want of a password: said only if the status still asks for one the
    /// screen can send; otherwise the state says what to do.
    PasswordMissing,
    /// A set-up whose outcome is not known: what to say depends on the status.
    SetUpUnknown,
    /// A confirm whose outcome is not known: what to say depends on the status.
    ConfirmUnknown,
    /// New recovery codes whose outcome is not known: what to say depends on the status.
    NewCodesUnknown,
    /// The factor was turned off: the status says what the server can do now.
    TurnedOff,
    /// Turning the factor off was refused as a conflict: the status says whether it was already
    /// off or the organisation now requires it.
    TurnOffConflict,
    /// The confirm was refused because another set-up, begun elsewhere, replaced the one shown:
    /// the status says whether the factor is on now or still off.
    SetUpReplaced,
}

/// The two-factor screen's state.
#[derive(Debug)]
pub(super) struct TwoFactorScreen {
    /// How the person signed in.
    way: SignInWay,
    /// Where the screen stands.
    state: State,
    /// The password field, while the factor is off; emptied when the set-up is sent.
    password: Secret,
    /// The code field, in the set-up and while the factor is on.
    code: Secret,
    /// Whether a server whose status does not name the proof asked for a password the screen did
    /// not offer: someone who signed in through the browser but also has a password the tenant
    /// takes. A status that names the proof overrides it.
    asks_password: bool,
    /// What the status read out, or the next one, is for.
    follow: Option<Follow>,
    /// The shell opened the screen in place of a request refused because the organisation
    /// requires the factor: Back makes the screen behind load again (`required.rs`).
    reloads_behind: bool,
    /// Whether Back is offered: not while the last status read said the organisation requires
    /// the factor and it is off, nor, on a screen opened for such a refusal, before a read has
    /// said otherwise. Back would only lead to a screen every request of which is refused.
    may_leave: bool,
    pub(super) status: Status,
}

/// Opens the screen for a person who signed in `way`, reading the status.
pub(super) fn open(way: SignInWay) -> Next {
    opening(way, false)
}

/// Opens the screen in place of a request refused because the organisation requires the factor
/// and the person's is off: as [`open`], with Back held back until the factor is on, and making
/// the screen behind load again.
pub(super) fn open_for_required(way: SignInWay) -> Next {
    opening(way, true)
}

/// The screen opened for a person who signed in `way`, reading the status; `for_required` when
/// it opens in place of a request refused for a factor the organisation requires.
fn opening(way: SignInWay, for_required: bool) -> Next {
    let screen = TwoFactorScreen {
        way,
        state: State::Loading,
        password: Secret::default(),
        code: Secret::default(),
        asks_password: false,
        follow: None,
        reloads_behind: for_required,
        may_leave: !for_required,
        status: Status::default(),
    };
    Next::Open(Screen::TwoFactor(Box::new(screen)), Some(status_ask()))
}

/// The request that reads the status.
fn status_ask() -> Ask {
    Ask::new(Purpose::TwoFactorStatus, Request::TwoFactorStatus)
}

impl TwoFactorScreen {
    /// Keeps `value` in the password field (off, where it is shown) or the code field (in the
    /// set-up and while on), whatever it is. The read-only fields refuse it; any other name is
    /// not a field here.
    pub(super) fn set_field(&mut self, name: &str, value: Value) -> Result<(), CommandError> {
        if self.shows_password() && name == PASSWORD {
            self.password.0 = value;
            return Ok(());
        }
        if self.shows_code() && name == CODE {
            self.code.0 = value;
            return Ok(());
        }
        if self.field_names().contains(&name) {
            return Err(CommandError::ReadOnly(name.to_owned()));
        }
        Err(CommandError::NoSuchField(name.to_owned()))
    }

    /// Does one of the screen's own actions (Back and Sign out are the shell's).
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let not_available = CommandError::NotAvailable(action);
        let is_on = matches!(self.state, State::On(_));
        let may_turn_off = self.may_turn_off();
        let ask = match action {
            Action::Reload if matches!(self.state, State::Failed) => self.reload(),
            Action::Discard if matches!(self.state, State::Codes(_)) => self.reload(),
            Action::SetUpTwoFactor => {
                let proof = self.proof().ok_or(not_available)?;
                self.password = Secret::default();
                Ask::new(Purpose::SetUpTwoFactor, Request::SetUpTwoFactor(proof))
            }
            Action::ConfirmTwoFactor => self.confirm_ask().ok_or(not_available)?,
            Action::NewRecoveryCodes if is_on => {
                let code = self.typed().ok_or(not_available)?;
                Ask::new(Purpose::NewRecoveryCodes, Request::NewRecoveryCodes(code))
            }
            Action::TurnOffTwoFactor if may_turn_off => {
                let code = self.typed().ok_or(not_available)?;
                Ask::new(Purpose::TurnOffTwoFactor, Request::TurnOffTwoFactor(code))
            }
            Action::Cancel => return self.cancel_set_up().ok_or(not_available),
            _ => return Err(not_available),
        };
        self.status.notice = None;
        Ok(Next::Stay(Some(ask)))
    }

    /// Drops what the screen shows and reads the status again: after Reload, and on leaving
    /// the recovery codes (which go at once).
    fn reload(&mut self) -> Ask {
        self.state = State::Loading;
        status_ask()
    }

    /// Gives up the set-up: the secret and the code go, and the screen is back where the set-up
    /// began. Nothing is sent: a set-up never confirmed is replaced by the next one. `None` when
    /// no set-up is shown.
    fn cancel_set_up(&mut self) -> Option<Next> {
        let status = match &self.state {
            State::SettingUp { status, .. } => *status,
            _ => return None,
        };
        self.state = State::Off(status);
        self.code = Secret::default();
        self.status.notice = None;
        Some(Next::Stay(None))
    }

    /// The confirm of the set-up shown, with the code field's code and the set-up's id; `None`
    /// when no set-up is shown or no code is typed.
    fn confirm_ask(&self) -> Option<Ask> {
        let State::SettingUp { secret, .. } = &self.state else { return None };
        let confirm = TwoFactorConfirm { code: self.typed()?, setup_id: secret.setup_id.clone() };
        Some(Ask::new(Purpose::ConfirmTwoFactor, Request::ConfirmTwoFactor(confirm)))
    }

    /// What proves who sets the factor up, when the factor is off and the server can set it up:
    /// what the set-up asks for ([`Asked`]), the password field's text that fits (a directory's
    /// also in at most as many bytes) and, for the directory, the user name its sign-in sent.
    fn proof(&self) -> Option<SetUpProof> {
        let asked = self.off_asked().filter(|_| self.can_set_up())?;
        match asked {
            Asked::Nothing => Some(SetUpProof { user_name: None, current_password: None }),
            Asked::Password => {
                let password = filled_text(&self.password.0, PASSWORD_MAX_LENGTH)?;
                Some(SetUpProof { user_name: None, current_password: Some(password) })
            }
            Asked::Directory => {
                let SignInWay::Directory { user_name } = &self.way else { return None };
                let max_length = DIRECTORY_PASSWORD_MAX_LENGTH;
                let password = filled_text(&self.password.0, max_length)
                    .filter(|password| password.len() <= usize::from(max_length))?;
                let user_name = Some(user_name.clone());
                Some(SetUpProof { user_name, current_password: Some(password) })
            }
            Asked::DirectoryWithoutName => None,
        }
    }

    /// What a set-up asks of the person while the factor is off; `None` in any other state.
    fn off_asked(&self) -> Option<Asked> {
        match self.state {
            State::Off(status) => Some(self.asked(status)),
            _ => None,
        }
    }

    /// What a set-up asks of the person by `status`, or by the way they signed in when it does
    /// not say.
    fn asked(&self, status: TwoFactorStatus) -> Asked {
        let proof = status.setup_proof.unwrap_or_else(|| self.guessed_proof());
        match (proof, &self.way) {
            (TwoFactorSetupProof::Password, _) => Asked::Password,
            (TwoFactorSetupProof::Directory, SignInWay::Directory { .. }) => Asked::Directory,
            (TwoFactorSetupProof::Directory, _) => Asked::DirectoryWithoutName,
            (TwoFactorSetupProof::Nothing, _) => Asked::Nothing,
        }
    }

    /// The proof guessed from the way the person signed in, for a server whose status does not
    /// name it: what the screen did before the status said.
    fn guessed_proof(&self) -> TwoFactorSetupProof {
        match self.way {
            SignInWay::Password => TwoFactorSetupProof::Password,
            SignInWay::Directory { .. } => TwoFactorSetupProof::Directory,
            SignInWay::Browser if self.asks_password => TwoFactorSetupProof::Password,
            SignInWay::Browser => TwoFactorSetupProof::Nothing,
        }
    }

    /// Whether the factor is off and the server can set it up.
    fn can_set_up(&self) -> bool {
        matches!(self.state, State::Off(status) if status.is_available)
    }

    /// The code field's code as it is sent, when it is filled with text that fits.
    fn typed(&self) -> Option<OneTimeCode> {
        typed_code(&self.code.0).map(OneTimeCode)
    }

    /// Whether the password field is shown: off, the server can set it up, and the set-up asks
    /// for a password the screen can send.
    fn shows_password(&self) -> bool {
        let asks = matches!(self.off_asked(), Some(Asked::Password | Asked::Directory));
        self.can_set_up() && asks
    }

    /// Whether the code field is shown: in the set-up and while the factor is on.
    fn shows_code(&self) -> bool {
        matches!(self.state, State::SettingUp { .. } | State::On(_))
    }

    /// Whether one of the four changes is out: Back waits for it, so its answer (recovery codes
    /// above all) is not lost.
    fn change_out(&self) -> bool {
        self.status.waiting.is_some_and(|waiting| waiting.purpose != Purpose::TwoFactorStatus)
    }

    /// Whether Turn off is offered: the factor is on and the organisation does not require it
    /// (the server would refuse it with `CONFLICT`).
    fn may_turn_off(&self) -> bool {
        matches!(self.state, State::On(status) if !status.is_required)
    }

    /// Whether Back makes the screen behind load again: the screen was opened in place of a
    /// request refused for a factor the organisation requires.
    pub(super) fn reloads_behind(&self) -> bool {
        self.reloads_behind
    }
}
