// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form's code step (#23). A person with two-factor sign-in on is refused with
//! `SECOND_FACTOR_REQUIRED` when the password (ERPCraft's own, or a directory's) was right but
//! the request carried no code. The form then shows one field, the code from the authenticator
//! app or a recovery code, and sends the whole sign-in again with it: the same request kind,
//! tenant, email and password, plus the code.
//!
//! The password left the shell with the first request, so the form keeps a copy of what it sent
//! from the moment it sends a password or directory sign-in until the answer comes, and past
//! that only while the code step is open. Cancel, a success, and any answer that brings the
//! three fields back drop it. The copy is never in a snapshot or in `Debug` output; the code is
//! shown in its field as typed (it is good for one sign-in only) but never in `Debug` output.
//!
//! At the code step a wrong, used or stale code (`SECOND_FACTOR_INVALID`) empties the field and
//! says so; a rate limit, an unavailable server or one that could not be reached keeps the step
//! with the message, so the person can try again; any other refusal (the password stopped being
//! right meanwhile) goes back to the three fields with the refusal's text.

use erpcraft_api::ErrorCode;
use serde_json::Value;

use crate::{Action, ActionState, Answer, CommandError, Credentials, Failure, FieldState, Request};

use super::super::offer::offer;
use super::super::status::{Ask, Purpose};
use super::super::text;
use super::{Secret, SignInScreen, Spec, field, filled_text};

/// The code field's name.
pub(super) const CODE: &str = "code";
/// The longest code the field takes: a recovery code with its hyphens and a few stray spaces
/// fits many times over. Its shape is the server's to judge.
const CODE_MAX_LENGTH: u16 = 64;

const CODE_SPEC: Spec = Spec { name: CODE, label: text::CODE_LABEL, max_length: CODE_MAX_LENGTH };

/// What an answer gives: a success, or why not.
type Outcome = Result<Answer, Failure>;

/// Which way the password was sent, so the code goes the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    /// ERPCraft's own password.
    Password,
    /// The tenant's directory.
    Directory,
}

impl Way {
    /// The action that sends this way, at the three fields and at the code step alike.
    fn action(self) -> Action {
        match self {
            Self::Password => Action::SignIn,
            Self::Directory => Action::SignInWithDirectory,
        }
    }

    /// The request that signs in this way with `credentials`.
    pub(super) fn ask(self, credentials: Credentials) -> Ask {
        match self {
            Self::Password => Ask::new(Purpose::SignIn, Request::SignIn(credentials)),
            Self::Directory => {
                Ask::new(Purpose::DirectorySignIn, Request::DirectorySignIn(credentials))
            }
        }
    }
}

/// The credentials last sent, password included and without a code. Its `Debug` shows nothing
/// of them.
struct Held(Credentials);

impl std::fmt::Debug for Held {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Held(..)")
    }
}

/// A password or directory sign-in sent, and, once the server asked for it, the code step.
#[derive(Debug)]
pub(super) struct SecondFactor {
    /// How it was sent.
    way: Way,
    /// What was sent.
    held: Held,
    /// Whether the server asked for a code: the code step is open.
    asked: bool,
    /// The code as typed (`null` until then).
    code: Secret,
}

impl SecondFactor {
    /// A sign-in just sent `way` with `credentials`, its answer still to come.
    pub(super) fn sent(way: Way, credentials: &Credentials) -> Self {
        Self { way, held: Held(credentials.clone()), asked: false, code: Secret::default() }
    }

    /// The code step's one field, the code, showing what was typed.
    pub(super) fn fields(&self) -> Vec<FieldState> {
        vec![field(&CODE_SPEC, &self.code.0)]
    }

    /// Continue (the action the password was sent with), enabled once the code is filled, and
    /// Cancel, back to the three fields; neither while the code is out.
    pub(super) fn actions(&self, busy: bool) -> Vec<ActionState> {
        let send = offer(self.way.action(), self.with_code().is_some(), busy);
        // Elsewhere Cancel is taken while busy (it gives up the wait for the browser); here it
        // waits for the code's answer, which may be a session.
        let cancel = offer(Action::Cancel, !busy, busy);
        vec![ActionState { label: text::CONTINUE.to_owned(), ..send }, cancel]
    }

    /// What was sent, with the code: when the code field holds text that fits and is more than
    /// white space, sent without white space at either end.
    fn with_code(&self) -> Option<Credentials> {
        let typed = filled_text(&self.code.0, CODE_MAX_LENGTH)?;
        let code = typed.trim();
        if code.is_empty() {
            return None;
        }
        Some(Credentials { code: Some(code.to_owned()), ..self.held.0.clone() })
    }
}

impl SignInScreen {
    /// The code step, when it is open.
    pub(super) fn code_step(&self) -> Option<&SecondFactor> {
        self.second.as_ref().filter(|second| second.asked)
    }

    /// Keeps `value` as the code, whatever it is; the code step has no other field.
    pub(super) fn set_code(&mut self, name: &str, value: Value) -> Result<(), CommandError> {
        let step = self.second.as_mut().filter(|second| second.asked);
        match (name, step) {
            (CODE, Some(step)) => {
                step.code.0 = value;
                Ok(())
            }
            _ => Err(CommandError::NoSuchField(name.to_owned())),
        }
    }

    /// Sends the sign-in again with the code, the way it was first sent.
    pub(super) fn send_code(&mut self, action: Action) -> Result<Ask, CommandError> {
        let step = self.code_step().filter(|step| step.way.action() == action);
        let way = step.map(|step| step.way);
        let credentials = step.and_then(SecondFactor::with_code);
        let (Some(way), Some(credentials)) = (way, credentials) else {
            return Err(CommandError::NotAvailable(action));
        };
        self.status.notice = None;
        Ok(way.ask(credentials))
    }

    /// Leaves the code step for the three fields, dropping what was held; the password must be
    /// typed again.
    pub(super) fn leave_code_step(&mut self) {
        self.second = None;
        self.status.notice = None;
    }

    /// Reads the answer to a password or directory sign-in for what concerns the second factor:
    /// the server asking for the code opens the code step, and the code step takes every answer
    /// but a success and a refusal that sends it back. `None` when it took the answer; the
    /// answer given back otherwise, with what was held dropped.
    pub(super) fn second_factor_answer(&mut self, outcome: Outcome) -> Option<Outcome> {
        let second = self.second.as_mut()?;
        if matches!(outcome, Ok(Answer::SignedIn)) {
            self.second = None;
            return Some(outcome);
        }
        if second.asked {
            return self.code_answer(outcome);
        }
        if refusal_code(&outcome) == Some(ErrorCode::SecondFactorRequired) {
            second.asked = true;
            second.code = Secret::default();
            self.status.info(text::CODE_WANTED);
            return None;
        }
        self.second = None;
        Some(outcome)
    }

    /// An answer at the code step other than a success. A second ask for the code (not
    /// expected) is taken as a wrong code; a failure that is no refusal (the server could not be
    /// reached) keeps the step as a rate limit does.
    fn code_answer(&mut self, outcome: Outcome) -> Option<Outcome> {
        match refusal_code(&outcome) {
            Some(ErrorCode::SecondFactorInvalid | ErrorCode::SecondFactorRequired) => {
                if let Some(second) = self.second.as_mut() {
                    second.code = Secret::default();
                }
                self.status.error(text::CODE_REFUSED);
                None
            }
            Some(ErrorCode::RateLimited | ErrorCode::Unavailable) | None => {
                self.status.unexpected(&outcome);
                None
            }
            Some(_) => {
                self.second = None;
                Some(outcome)
            }
        }
    }
}

/// The code of a refusal, if `outcome` is one.
fn refusal_code(outcome: &Outcome) -> Option<ErrorCode> {
    match outcome {
        Err(Failure::Refused(error)) => Some(error.code),
        _ => None,
    }
}
