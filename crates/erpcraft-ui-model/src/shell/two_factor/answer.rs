// SPDX-License-Identifier: AGPL-3.0-only
//! The two-factor screen's answers. A status read sets the state; a change moves to the state it
//! leads to, or stays with a text. A change refused because the state moved on meanwhile
//! (`CONFLICT`, `UNAVAILABLE`), or whose outcome is not known (`Failure::OutcomeUnknown`), reads
//! the status again and says what follows from it; nothing is ever sent again by itself. A wrong
//! code empties the code field. `SignedOut` never gets here: the shell ends the session first.

use erpcraft_api::{ApiError, ErrorCode};

use crate::{Answer, Failure, TwoFactorStatus};

use super::super::entry::Secret;
use super::super::screen::Next;
use super::super::status::Purpose;
use super::super::text;
use super::{Follow, State, TwoFactorScreen, status_ask};

/// What an answer gives: a success, or why not.
type Outcome = Result<Answer, Failure>;

/// What a change sent with a code says when it is refused or its answer is lost.
struct CodeTexts {
    /// A wrong, used or old code (`SECOND_FACTOR_INVALID`).
    wrong: &'static str,
    /// The state moved on meanwhile (`CONFLICT`).
    conflict: &'static str,
    /// The server cannot check a code from the app now (`UNAVAILABLE`).
    unavailable: &'static str,
    /// What the status read after a lost answer is for.
    unknown: Follow,
}

/// The confirm's texts.
const CONFIRM: CodeTexts = CodeTexts {
    wrong: text::CONFIRM_CODE_REFUSED,
    conflict: text::SET_UP_CONFLICT,
    unavailable: text::UNAVAILABLE_CONFIRM,
    unknown: Follow::ConfirmUnknown,
};
/// The texts of new recovery codes.
const NEW_CODES: CodeTexts = CodeTexts {
    wrong: text::CODE_REFUSED,
    conflict: text::ALREADY_OFF,
    unavailable: text::UNAVAILABLE_CODE,
    unknown: Follow::Say(text::NEW_CODES_UNKNOWN),
};
/// The texts of turning the factor off.
const TURN_OFF: CodeTexts = CodeTexts {
    wrong: text::CODE_REFUSED,
    conflict: text::ALREADY_OFF,
    unavailable: text::UNAVAILABLE_CODE,
    unknown: Follow::Say(text::TURN_OFF_UNKNOWN),
};

impl TwoFactorScreen {
    /// Reads the answer to the request made for `purpose`.
    pub(in super::super) fn answer(&mut self, purpose: Purpose, outcome: Outcome) -> Next {
        match (purpose, outcome) {
            (Purpose::TwoFactorStatus, Ok(Answer::TwoFactorStatus(status))) => {
                self.show_status(status);
                Next::Stay(None)
            }
            (Purpose::TwoFactorStatus, outcome) => {
                // The follow-up, if any, waits for a read that works.
                self.state = State::Failed;
                self.code = Secret::default();
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
            (Purpose::SetUpTwoFactor, outcome) => self.set_up_answer(outcome),
            (
                Purpose::ConfirmTwoFactor | Purpose::NewRecoveryCodes,
                Ok(Answer::RecoveryCodes(codes)),
            ) => {
                self.state = State::Codes(codes);
                self.code = Secret::default();
                Next::Stay(None)
            }
            (Purpose::ConfirmTwoFactor, Err(failure)) => self.code_failed(failure, &CONFIRM),
            (Purpose::NewRecoveryCodes, Err(failure)) => self.code_failed(failure, &NEW_CODES),
            (Purpose::TurnOffTwoFactor, Ok(Answer::Done)) => {
                self.turned_off();
                Next::Stay(None)
            }
            (Purpose::TurnOffTwoFactor, Err(failure)) => self.code_failed(failure, &TURN_OFF),
            (_, outcome) => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// The status came: the state it gives (a set-up still shown is kept while the factor is off
    /// after a confirm whose outcome was not known), with what the read was for said.
    fn show_status(&mut self, status: TwoFactorStatus) {
        let follow = self.follow.take();
        let keep_set_up = follow == Some(Follow::ConfirmUnknown) && !status.is_on;
        let before = std::mem::replace(&mut self.state, State::Loading);
        self.state = match before {
            State::SettingUp { secret, .. } if keep_set_up => State::SettingUp { status, secret },
            _ if status.is_on => State::On(status),
            _ => State::Off(status),
        };
        self.code = Secret::default();
        let said = match follow {
            Some(Follow::Say(said)) => said,
            Some(Follow::ConfirmUnknown) => self.confirm_unknown_text(),
            None => return,
        };
        self.status.error(said);
    }

    /// What follows from a confirm whose outcome was not known, by the state the status gave.
    fn confirm_unknown_text(&self) -> &'static str {
        match self.state {
            State::On(_) => text::CONFIRM_UNKNOWN_ON,
            State::SettingUp { .. } => text::CONFIRM_UNKNOWN_OFF,
            _ => text::CONFIRM_UNKNOWN_RESTART,
        }
    }

    /// The answer to a set-up: the secret begins it; a wrong or missing password stays with its
    /// text; a factor already on or a server that cannot set it up reads the status again.
    fn set_up_answer(&mut self, outcome: Outcome) -> Next {
        match outcome {
            Ok(Answer::TwoFactorSecret(secret)) => {
                // Not expected: the screen is busy, so off, while a set-up is out.
                let State::Off(status) = self.state else { return self.say(text::UNEXPECTED) };
                self.state = State::SettingUp { status, secret };
                self.code = Secret::default();
                Next::Stay(None)
            }
            Err(Failure::Refused(error)) => match error.code {
                ErrorCode::Unauthenticated => self.say(text::PASSWORD_REFUSED),
                ErrorCode::ValidationFailed => self.say(text::PASSWORD_MISSING),
                ErrorCode::Conflict => self.read_again(Follow::Say(text::ALREADY_ON)),
                ErrorCode::Unavailable => self.read_again(Follow::Say(text::UNAVAILABLE_SET_UP)),
                _ => self.say_message(&error),
            },
            Err(Failure::OutcomeUnknown) => self.read_again(Follow::Say(text::SET_UP_UNKNOWN)),
            outcome => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// A change sent with a code failed: a wrong code empties the field; a conflict, a server
    /// that cannot check the code, or a lost answer reads the status again (the code goes too);
    /// anything else stays with its text and the code, so trying again is one press.
    fn code_failed(&mut self, failure: Failure, texts: &CodeTexts) -> Next {
        match failure {
            Failure::Refused(error) => match error.code {
                ErrorCode::SecondFactorInvalid => {
                    self.code = Secret::default();
                    self.say(texts.wrong)
                }
                ErrorCode::Conflict => self.read_again(Follow::Say(texts.conflict)),
                ErrorCode::Unavailable => self.read_again(Follow::Say(texts.unavailable)),
                _ => self.say_message(&error),
            },
            Failure::OutcomeUnknown => self.read_again(texts.unknown),
            failure => {
                self.status.failed(&failure);
                Next::Stay(None)
            }
        }
    }

    /// The factor was turned off: off, with what the server could do before, and an info notice.
    fn turned_off(&mut self) {
        let is_available = match self.state {
            State::On(status) => status.is_available,
            _ => true,
        };
        let status = TwoFactorStatus { is_on: false, recovery_codes_left: 0, is_available };
        self.state = State::Off(status);
        self.code = Secret::default();
        self.status.info(text::TURNED_OFF);
    }

    /// Reads the status again, for `follow`; the code goes, and the notice waits for the answer.
    fn read_again(&mut self, follow: Follow) -> Next {
        self.follow = Some(follow);
        self.code = Secret::default();
        self.status.notice = None;
        Next::Stay(Some(status_ask()))
    }

    /// Stays, saying `said` as an error.
    fn say(&mut self, said: &'static str) -> Next {
        self.status.error(said);
        Next::Stay(None)
    }

    /// Stays, showing the server's message for a refusal with no text of its own here (a rate
    /// limit, above all).
    fn say_message(&mut self, error: &ApiError) -> Next {
        self.status.error(error.message.clone());
        Next::Stay(None)
    }
}
