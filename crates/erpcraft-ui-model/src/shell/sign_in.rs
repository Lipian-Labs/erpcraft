// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form: tenant, email and password. The password is held only until the form is
//! sent: it moves into the request, and it is never in a snapshot or in `Debug` output.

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

/// A password as typed. Its `Debug` shows nothing of it.
#[derive(Default)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

/// The sign-in form's state.
#[derive(Debug, Default)]
pub(super) struct SignInScreen {
    tenant: String,
    email: String,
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
            field(TENANT, text::TENANT_LABEL, TENANT_MAX_LENGTH, &self.tenant),
            field(EMAIL, text::EMAIL_LABEL, EMAIL_MAX_LENGTH, &self.email),
            FieldState {
                value: Value::Null,
                secret: true,
                ..field(PASSWORD, text::PASSWORD_LABEL, PASSWORD_MAX_LENGTH, "")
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

    /// Sign in, enabled once all three fields are filled.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let filled = [&self.tenant, &self.email, &self.password.0].iter().all(|v| !v.is_empty());
        vec![offer(Action::SignIn, filled, self.status.busy())]
    }

    /// Puts a string (or `null`, for empty) into one of the three fields.
    pub(super) fn set_field(&mut self, name: &str, value: Value) -> Result<(), CommandError> {
        let (slot, max_length) = match name {
            TENANT => (&mut self.tenant, TENANT_MAX_LENGTH),
            EMAIL => (&mut self.email, EMAIL_MAX_LENGTH),
            PASSWORD => (&mut self.password.0, PASSWORD_MAX_LENGTH),
            _ => return Err(CommandError::NoSuchField(name.to_owned())),
        };
        let typed = match value {
            Value::Null => String::new(),
            Value::String(typed) if typed.chars().count() <= usize::from(max_length) => typed,
            _ => return Err(CommandError::WrongType(name.to_owned())),
        };
        *slot = typed;
        Ok(())
    }

    /// Sends the form. The password leaves the shell with the request.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        if action != Action::SignIn {
            return Err(CommandError::NotAvailable(action));
        }
        self.status.notice = None;
        let credentials = Credentials {
            tenant: self.tenant.clone(),
            email: self.email.clone(),
            password: std::mem::take(&mut self.password.0),
        };
        Ok(Next::Stay(Some(Ask::new(Purpose::SignIn, Request::SignIn(credentials)))))
    }

    /// Reads the answer to the sign-in or the sign-out.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match (purpose, outcome) {
            (Purpose::SignIn, Ok(Answer::SignedIn)) => {
                let ask = Ask::new(Purpose::RecordTypes, Request::RecordTypes);
                Next::Replace(Screen::Home(HomeScreen::default()), Some(ask))
            }
            // Signing out ends at this form whatever the server answered.
            (Purpose::SignOut, _) => Next::Stay(None),
            (_, outcome) => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }
}

/// One of the form's text fields.
fn field(name: &str, label: &str, max_length: u16, value: &str) -> FieldState {
    FieldState {
        name: name.to_owned(),
        label: label.to_owned(),
        kind: FieldKind::Data { max_length },
        value: if value.is_empty() { Value::Null } else { Value::String(value.to_owned()) },
        required: true,
        read_only: false,
        secret: false,
        error: None,
    }
}
