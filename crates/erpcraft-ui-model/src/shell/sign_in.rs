// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form: tenant, email and password. Each holds exactly what was last sent, with an
//! error when it is not text or too long. The password field is emptied when the form is sent:
//! the password moves into the request (a copy waits for the answer, in case a code is asked
//! for, below), and it is never in a snapshot or in `Debug` output. The tenant's name
//! is sent without white space at either end: the server names a tenant by its exact bytes, and
//! whoever runs the shell keeps the name as sent for every later request.
//!
//! Leaving the tenant field asks which ways that tenant signs in (#102). The form does not wait
//! for the answer: it keeps taking typing, and the answer counts only if the tenant field still
//! names the tenant it was asked for. With a provider, the form offers "Sign in with <provider>"
//! beside the password, first when the tenant has turned passwords off (a local administrator
//! still signs in with one). That sign-in waits for the browser, and Cancel gives it up.
//!
//! When the tenant's provider is an LDAP directory (#103) there is no browser: the email field
//! is labelled "Email or user name", and "Sign in with <directory>" sends that field and the
//! password to the server, which checks them against the directory. It is enabled, as the
//! password's button is, once all three fields are filled; Enter does it then. "Sign in with
//! password" goes on using the same two fields. The password is emptied when either is sent, so
//! it is gone whatever the answer; a refusal, "not linked", the rate limit and "unavailable" each
//! have their own text.
//!
//! A person with two-factor sign-in on (#23) is asked for a code after a right password, with
//! either button: the form then shows only the code field until the code signs them in or they
//! cancel (`sign_in/code.rs`). For that, the form keeps a copy of what it sent until the answer
//! comes, and past that only while it asks for the code.

mod code;

use erpcraft_api::FieldKind;
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, CommandError, Credentials, Failure, FieldState, Request,
    RequestId, Route, SectionState, SignInMethods, SignInProvider, SignInProviderKind, Snapshot,
};

use super::entry::{CODE, Secret, filled_text};
use super::home::HomeScreen;
use super::offer::offer;
use super::screen::{Next, Screen};
use super::status::{Ask, Purpose, Status};
use super::text;
use super::two_factor::SignInWay;
use super::value_check::{Issue, check};
use code::{SecondFactor, Way};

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
pub(super) const PASSWORD_MAX_LENGTH: u16 = 128;
/// The longest password a directory is asked about, in bytes (erpcraft-directory's
/// `MAX_PASSWORD_BYTES`); the field takes as many characters when the tenant has a directory.
pub(super) const DIRECTORY_PASSWORD_MAX_LENGTH: u16 = 1_024;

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

/// How a tenant signs in, as the server said.
#[derive(Debug)]
struct Known {
    /// The tenant asked about.
    tenant: String,
    /// Its answer.
    methods: SignInMethods,
}

/// A question about a tenant's sign-in methods still out.
#[derive(Debug)]
struct Lookup {
    /// The request's number.
    id: RequestId,
    /// The tenant asked about.
    tenant: String,
}

/// The sign-in form's state: each field exactly as last sent (`null` until then), and what is
/// known of the tenant's sign-in methods.
#[derive(Debug, Default)]
pub(super) struct SignInScreen {
    tenant: Value,
    email: Value,
    password: Secret,
    /// The last answer about a tenant's sign-in methods, for the tenant it was asked about.
    known: Option<Known>,
    /// The question still out, if any; the screen is not busy for it.
    lookup: Option<Lookup>,
    /// The password or directory sign-in out, and the code step once the server asks for a
    /// code; `None` with the three fields shown and nothing of the kind out.
    second: Option<SecondFactor>,
    pub(super) status: Status,
}

impl SignInScreen {
    /// An empty form showing `notice`.
    pub(super) fn with_error(notice: &str) -> Self {
        let mut screen = Self::default();
        screen.status.error(notice);
        screen
    }

    /// What the form shows: its three fields, or the code step's one.
    pub(super) fn snapshot(&self) -> Snapshot {
        let fields = match self.code_step() {
            Some(step) => step.fields(),
            None => self.form_fields(),
        };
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

    /// The three fields: tenant, email (or user name, for a directory) and password, whose
    /// value is never shown.
    fn form_fields(&self) -> Vec<FieldState> {
        let email_label =
            if self.has_directory() { text::EMAIL_OR_USER_NAME_LABEL } else { text::EMAIL_LABEL };
        let password_spec = Spec { max_length: self.password_max_length(), ..PASSWORD_SPEC };
        let password = field(&password_spec, &self.password.0);
        vec![
            field(&TENANT_SPEC, &self.tenant),
            FieldState { label: email_label.to_owned(), ..field(&EMAIL_SPEC, &self.email) },
            FieldState {
                value: Value::Null,
                secret: true,
                sensitive: false,
                error: password.error.clone().or_else(|| self.password_bytes_error()),
                ..password
            },
        ]
    }

    /// Sign in, enabled once all three fields hold text that fits. With a provider known for
    /// the tenant in the field, also "Sign in with <provider>", first when only local
    /// administrators may use a password: through the browser, always enabled, or with the
    /// directory, enabled as the password's is. Cancel while the browser is out. At the code
    /// step, Continue and Cancel.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        if let Some(step) = self.code_step() {
            return step.actions(busy);
        }
        let is_filled = self.credentials().is_some();
        let password = offer(Action::SignIn, is_filled, busy);
        let mut actions = match self.provider() {
            None => vec![password],
            Some((methods, provider)) => {
                let password =
                    ActionState { label: text::SIGN_IN_WITH_PASSWORD.to_owned(), ..password };
                let way = match provider.kind {
                    SignInProviderKind::Browser => offer(Action::SignInWithProvider, true, busy),
                    SignInProviderKind::Directory => {
                        let is_filled = self.directory_credentials().is_some();
                        offer(Action::SignInWithDirectory, is_filled, busy)
                    }
                };
                let with_provider =
                    ActionState { label: text::sign_in_with(&provider.label), ..way };
                if methods.password {
                    vec![password, with_provider]
                } else {
                    vec![with_provider, password]
                }
            }
        };
        if self.waiting_for_browser() {
            actions.push(offer(Action::Cancel, true, busy));
        }
        actions
    }

    /// Keeps `value` as one of the three fields, or as the code at the code step, whatever it is
    /// (the shell has already refused a value over the cap).
    pub(super) fn set_field(&mut self, name: &str, value: Value) -> Result<(), CommandError> {
        if self.code_step().is_some() {
            return self.set_code(name, value);
        }
        let slot = match name {
            TENANT => &mut self.tenant,
            EMAIL => &mut self.email,
            PASSWORD => &mut self.password.0,
            _ => return Err(CommandError::NoSuchField(name.to_owned())),
        };
        *slot = value;
        Ok(())
    }

    /// The user left the field `name`: the tenant to ask about, when the tenant field names one,
    /// nothing is known or asked of that tenant yet, and no sign-in is out. Leaving any of the
    /// three asks, so a question that failed is asked again as the user goes on. Leaving the
    /// code field asks nothing.
    pub(super) fn leave_field(&self, name: &str) -> Result<Option<String>, CommandError> {
        let at_code_step = self.code_step().is_some();
        match name {
            CODE if at_code_step => return Ok(None),
            TENANT | EMAIL | PASSWORD if !at_code_step => {}
            _ => return Err(CommandError::NoSuchField(name.to_owned())),
        }
        let Some(tenant) = tenant_name(&self.tenant) else { return Ok(None) };
        let known = self.known.as_ref().is_some_and(|known| known.tenant == tenant);
        let asked = self.lookup.as_ref().is_some_and(|lookup| lookup.tenant == tenant);
        let ask = !known && !asked && !self.status.busy();
        Ok(ask.then_some(tenant))
    }

    /// Notes that request `id` asks about `tenant`'s sign-in methods; an earlier question's
    /// answer is dropped from now on.
    pub(super) fn looking_up(&mut self, id: RequestId, tenant: String) {
        self.lookup = Some(Lookup { id, tenant });
    }

    /// Whether `id` is the question about sign-in methods still out.
    pub(super) fn is_lookup(&self, id: RequestId) -> bool {
        self.lookup.as_ref().is_some_and(|lookup| lookup.id == id)
    }

    /// Takes the answer to the question still out. It counts only while the tenant field names
    /// the tenant asked about. A refusal with a code this build does not know shows the server's
    /// message, unless a sign-in is out (its answer has the notice); any other failure, or an
    /// answer of another kind, changes nothing.
    pub(super) fn methods_answer(&mut self, outcome: Result<Answer, Failure>) {
        let Some(lookup) = self.lookup.take() else { return };
        if tenant_name(&self.tenant).as_deref() != Some(lookup.tenant.as_str()) {
            return;
        }
        match outcome {
            Ok(Answer::SignInMethods(methods)) => {
                self.known = Some(Known { tenant: lookup.tenant, methods });
            }
            Err(Failure::RefusedUnknown(message)) if !self.status.busy() => {
                self.status.error(message);
            }
            _ => {}
        }
    }

    /// Sends the form, with the password or through the provider, or the code at the code step.
    /// The password field is emptied: for the provider the password is dropped (as the view
    /// drops it); with the password or the directory a copy is kept until the answer says
    /// whether a code is needed.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        if self.code_step().is_some() {
            return self.send_code(action).map(|ask| Next::Stay(Some(ask)));
        }
        let ask = match action {
            Action::SignIn => {
                let credentials = self.credentials().ok_or(CommandError::NotAvailable(action))?;
                self.send(Way::Password, credentials)
            }
            Action::SignInWithProvider => {
                let tenant = self
                    .provider()
                    .filter(|(_, provider)| matches!(provider.kind, SignInProviderKind::Browser))
                    .and_then(|_| tenant_name(&self.tenant))
                    .ok_or(CommandError::NotAvailable(action))?;
                self.status.info(text::PROVIDER_WAITING);
                self.second = None;
                Ask::new(Purpose::ProviderSignIn, Request::ProviderSignIn { tenant })
            }
            Action::SignInWithDirectory => {
                let credentials = self
                    .directory_credentials()
                    .filter(|_| self.has_directory())
                    .ok_or(CommandError::NotAvailable(action))?;
                self.send(Way::Directory, credentials)
            }
            _ => return Err(CommandError::NotAvailable(action)),
        };
        self.password.0 = Value::Null;
        Ok(Next::Stay(Some(ask)))
    }

    /// The request that signs in `way` with `credentials`, keeping a copy of them in case the
    /// server asks for a code.
    fn send(&mut self, way: Way, credentials: Credentials) -> Ask {
        self.status.notice = None;
        self.second = Some(SecondFactor::sent(way, &credentials));
        way.ask(credentials)
    }

    /// At the code step, goes back to the three fields, dropping what was held. Otherwise gives
    /// up the sign-in through the provider the form waits for: the form stops waiting, so its
    /// answer is dropped. The number of the request given up, if one was out.
    pub(super) fn cancel(&mut self) -> Option<RequestId> {
        if self.code_step().is_some() {
            self.leave_code_step();
            return None;
        }
        if !self.waiting_for_browser() {
            return None;
        }
        let waiting = self.status.waiting.take()?;
        self.status.notice = None;
        Some(waiting.id)
    }

    /// Reads the answer to a sign-in or the sign-out. What concerns the second factor is read
    /// first; an answer that brings the three fields back is then read as before.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        let is_password = matches!(purpose, Purpose::SignIn | Purpose::DirectorySignIn);
        let outcome = if is_password { self.second_factor_answer(outcome) } else { Some(outcome) };
        let Some(outcome) = outcome else { return Next::Stay(None) };
        match (purpose, outcome) {
            (
                Purpose::SignIn | Purpose::ProviderSignIn | Purpose::DirectorySignIn,
                Ok(Answer::SignedIn),
            ) => {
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
            (Purpose::DirectorySignIn, Err(Failure::Refused(error))) => {
                match text::directory_error(error.code) {
                    Some(said) => self.status.error(said),
                    None => self.status.error(error.message),
                }
                Next::Stay(None)
            }
            (_, outcome) => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// How a sign-in made for `purpose` signs the person in, read just before its answer is: a
    /// password, the directory (with the user name it sent, which setting up two-factor sign-in
    /// sends again) or the browser. `None` for any other purpose. It holds no password.
    pub(super) fn sign_in_way(&self, purpose: Purpose) -> Option<SignInWay> {
        match purpose {
            Purpose::SignIn => Some(SignInWay::Password),
            Purpose::ProviderSignIn => Some(SignInWay::Browser),
            Purpose::DirectorySignIn => {
                let sent = self.second.as_ref().map(|second| second.sent_email().to_owned());
                let user_name = sent.or_else(|| filled_text(&self.email, EMAIL_MAX_LENGTH))?;
                Some(SignInWay::Directory { user_name })
            }
            _ => None,
        }
    }

    /// The three fields as credentials for ERPCraft's own password, when each holds text that fits.
    fn credentials(&self) -> Option<Credentials> {
        self.credentials_up_to(PASSWORD_MAX_LENGTH)
    }

    /// The three fields as credentials for the directory, whose passwords may be longer and are
    /// measured in bytes.
    fn directory_credentials(&self) -> Option<Credentials> {
        self.credentials_up_to(DIRECTORY_PASSWORD_MAX_LENGTH).filter(|credentials| {
            credentials.password.len() <= usize::from(DIRECTORY_PASSWORD_MAX_LENGTH)
        })
    }

    fn credentials_up_to(&self, password_max_length: u16) -> Option<Credentials> {
        Some(Credentials {
            tenant: tenant_name(&self.tenant)?,
            email: filled_text(&self.email, EMAIL_MAX_LENGTH)?,
            password: filled_text(&self.password.0, password_max_length)?,
            code: None,
        })
    }

    /// How many characters the password field takes: a directory's passwords may be longer.
    fn password_max_length(&self) -> u16 {
        if self.has_directory() { DIRECTORY_PASSWORD_MAX_LENGTH } else { PASSWORD_MAX_LENGTH }
    }

    /// Why a directory cannot be asked about a password that has few enough characters, but too
    /// many bytes: letters beyond the plain ones take two to four each.
    fn password_bytes_error(&self) -> Option<String> {
        let bytes = self.password.0.as_str().map_or(0, str::len);
        let is_too_long = bytes > usize::from(DIRECTORY_PASSWORD_MAX_LENGTH);
        (self.has_directory() && is_too_long).then(|| text::PASSWORD_TOO_MANY_BYTES.to_owned())
    }

    /// The provider of the tenant the field names now, with that tenant's methods, if the
    /// server said it has one.
    fn provider(&self) -> Option<(&SignInMethods, &SignInProvider)> {
        let known = self.known.as_ref()?;
        let named = tenant_name(&self.tenant)?;
        if known.tenant != named {
            return None;
        }
        let provider = known.methods.provider.as_ref()?;
        Some((&known.methods, provider))
    }

    /// Whether the tenant the field names signs in with a directory, as the server said.
    fn has_directory(&self) -> bool {
        self.provider()
            .is_some_and(|(_, provider)| matches!(provider.kind, SignInProviderKind::Directory))
    }

    /// Whether the form waits for the browser to come back.
    fn waiting_for_browser(&self) -> bool {
        self.status.waiting.is_some_and(|waiting| waiting.purpose == Purpose::ProviderSignIn)
    }
}

/// Whether a field's value is text of at most `max_length` characters, or why not.
fn checked(value: &Value, max_length: u16) -> Result<Value, Issue> {
    check(&FieldKind::Data { max_length }, value)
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
        sensitive: false,
        scannable: false,
        error: checked(value, spec.max_length).err().map(text::issue_text),
    }
}
