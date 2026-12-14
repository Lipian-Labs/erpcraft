// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form: tenant, email and password. Each holds exactly what was last sent, with an
//! error when it is not text or too long. The password is held only until the form is sent: it
//! moves into the request, and it is never in a snapshot or in `Debug` output. The tenant's name
//! is sent without white space at either end: the server names a tenant by its exact bytes, and
//! whoever runs the shell keeps the name as sent for every later request.

use erpcraft_api::FieldKind;
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, CommandError, Credentials, Failure, FieldState, Request, Route,
    SectionState, Snapshot,
};

use super::home::HomeScreen;
use super::offer::offer;
use super::screen::{Next, Screen};
use super::status::{Ask, Purpose, Status};
use super::text;
use super::value_check::{Issue, check, is_filled};

/// The tenant field's name.
pub(super) const TENANT: &str = "tenant";
/// The email field's name.
pub(super) const EMAIL: &str = "email";
/// The password field's name.
pub(super) const PASSWORD: &str = "password";
/// The longest tenant name the form takes.
const TENANT_MAX_LENGTH: u16 = 140;
/// The longest email the form takes (RFC 5321's limit on a path).
const EMAIL_MAX_LENGTH: u16 = 254;
/// The longest password the form takes, in characters (erpcraft-auth's `MAX_PASSWORD_CHARS`).
const PASSWORD_MAX_LENGTH: u16 = 128;

/// What the form shows of one of its fields besides the value.
struct Spec {
    name: &'static str,
    label: &'static str,
    max_length: u16,
}

const TENANT_SPEC: Spec =
    Spec { name: TENANT, label: text::TENANT_LABEL, max_length: TENANT_MAX_LENGTH };
const EMAIL_SPEC: Spec =
    Spec { name: EMAIL, label: text::EMAIL_LABEL, max_length: EMAIL_MAX_LENGTH };
const PASSWORD_SPEC: Spec =
    Spec { name: PASSWORD, label: text::PASSWORD_LABEL, max_length: PASSWORD_MAX_LENGTH };

/// A password as typed. Its `Debug` shows nothing of it.
#[derive(Default)]
struct Secret(Value);

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

/// The sign-in form's state: each field exactly as last sent (`null` until then).
#[derive(Debug, Default)]
pub(super) struct SignInScreen {
    tenant: Value,
    email: Value,
    password: Secret,
    pub(super) status: Status,
}

impl SignInScreen {
    /// An empty form showing `notice`.
    pub(super) fn with_error(notice: &str) -> Self {
        let mut screen = Self::default();
        screen.status.error(notice);
        screen
    }

    /// What the form shows.
    pub(super) fn snapshot(&self) -> Snapshot {
        let fields = vec![
            field(&TENANT_SPEC, &self.tenant),
            field(&EMAIL_SPEC, &self.email),
            FieldState {
                value: Value::Null,
                secret: true,
                ..field(&PASSWORD_SPEC, &self.password.0)
            },
        ];
        Snapshot {
            route: Route::SignIn,
            title: text::SIGN_IN_TITLE.to_owned(),
            busy: self.status.busy(),
            notice: self.status.notice.clone(),
            sections: vec![SectionState { label: None, fields }],
            table: None,
            actions: self.actions(),
        }
    }

    /// Sign in, enabled once all three fields hold text that fits.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        vec![offer(Action::SignIn, self.credentials().is_some(), self.status.busy())]
    }

    /// Keeps `value` as one of the three fields, whatever it is (the shell has already refused a
    /// value over the cap).
    pub(super) fn set_field(&mut self, name: &str, value: Value) -> Result<(), CommandError> {
        let slot = match name {
            TENANT => &mut self.tenant,
            EMAIL => &mut self.email,
            PASSWORD => &mut self.password.0,
            _ => return Err(CommandError::NoSuchField(name.to_owned())),
        };
        *slot = value;
        Ok(())
    }

    /// Sends the form. The password leaves the shell with the request.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let credentials = self
            .credentials()
            .filter(|_| action == Action::SignIn)
            .ok_or(CommandError::NotAvailable(action))?;
        self.status.notice = None;
        self.password.0 = Value::Null;
        Ok(Next::Stay(Some(Ask::new(Purpose::SignIn, Request::SignIn(credentials)))))
    }

    /// Reads the answer to the sign-in or the sign-out.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match (purpose, outcome) {
            (Purpose::SignIn, Ok(Answer::SignedIn)) => {
                let ask = Ask::new(Purpose::RecordTypes, Request::RecordTypes);
                Next::Replace(Screen::Home(HomeScreen::default()), Some(ask))
            }
            // Signing out ends at this form whatever the server answered. When it is not known
            // that the server ended the session, the user is told, and can still sign in.
            (Purpose::SignOut, outcome) => {
                let unconfirmed = matches!(
                    outcome,
                    Ok(Answer::SessionEnded { revoked: false })
                        | Err(Failure::Unreachable | Failure::OutcomeUnknown)
                );
                if unconfirmed {
                    self.status.info(text::SIGN_OUT_UNCONFIRMED);
                }
                Next::Stay(None)
            }
            (_, outcome) => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// The three fields as credentials, when each holds text that fits.
    fn credentials(&self) -> Option<Credentials> {
        Some(Credentials {
            tenant: tenant_name(&self.tenant)?,
            email: filled_text(&self.email, EMAIL_MAX_LENGTH)?,
            password: filled_text(&self.password.0, PASSWORD_MAX_LENGTH)?,
        })
    }
}

/// Whether a field's value is text of at most `max_length` characters, or why not.
fn checked(value: &Value, max_length: u16) -> Result<Value, Issue> {
    check(&FieldKind::Data { max_length }, value)
}

/// The field's text, if it is filled and fits.
fn filled_text(value: &Value, max_length: u16) -> Option<String> {
    let value = checked(value, max_length).ok().filter(is_filled)?;
    value.as_str().map(str::to_owned)
}

/// The tenant's name as sent: the field's text without white space at either end, which no
/// tenant's name holds (a space typed or pasted after it would name another tenant); inner
/// spaces stay. `None` when the field is not filled text that fits, or holds only white space.
fn tenant_name(value: &Value) -> Option<String> {
    let text = filled_text(value, TENANT_MAX_LENGTH)?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// One of the form's text fields, showing `value` as sent.
fn field(spec: &Spec, value: &Value) -> FieldState {
    FieldState {
        name: spec.name.to_owned(),
        label: spec.label.to_owned(),
        kind: FieldKind::Data { max_length: spec.max_length },
        value: value.clone(),
        required: true,
        read_only: false,
        secret: false,
        error: checked(value, spec.max_length).err().map(text::issue_text),
    }
}
