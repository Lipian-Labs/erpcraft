// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in form: tenant, email and password. Each holds exactly what was last sent, with an
//! error when it is not text or too long. The password is held only until the form is sent: it
//! moves into the request, and it is never in a snapshot or in `Debug` output. The tenant's name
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

use erpcraft_api::FieldKind;
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, CommandError, Credentials, Failure, FieldState, Request,
    RequestId, Route, SectionState, SignInMethods, SignInProvider, SignInProviderKind, Snapshot,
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
/// The longest password a directory is asked about, in bytes (erpcraft-directory's
/// `MAX_PASSWORD_BYTES`); the field takes as many characters when the tenant has a directory.
const DIRECTORY_PASSWORD_MAX_LENGTH: u16 = 1_024;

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
        let email_label =
            if self.has_directory() { text::EMAIL_OR_USER_NAME_LABEL } else { text::EMAIL_LABEL };
        let password_spec = Spec { max_length: self.password_max_length(), ..PASSWORD_SPEC };
        let password = field(&password_spec, &self.password.0);
        let fields = vec![
            field(&TENANT_SPEC, &self.tenant),
            FieldState { label: email_label.to_owned(), ..field(&EMAIL_SPEC, &self.email) },
            FieldState {
                value: Value::Null,
                secret: true,
                error: password.error.clone().or_else(|| self.password_bytes_error()),
                ..password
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

    /// Sign in, enabled once all three fields hold text that fits. With a provider known for
    /// the tenant in the field, also "Sign in with <provider>", first when only local
    /// administrators may use a password: through the browser, always enabled, or with the
    /// directory, enabled as the password's is. Cancel while the browser is out.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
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

    /// The user left the field `name`: the tenant to ask about, when the tenant field names one,
    /// nothing is known or asked of that tenant yet, and no sign-in is out. Leaving any of the
    /// three asks, so a question that failed is asked again as the user goes on.
    pub(super) fn leave_field(&self, name: &str) -> Result<Option<String>, CommandError> {
        match name {
            TENANT | EMAIL | PASSWORD => {}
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
    /// the tenant asked about; a failure, or an answer of another kind, changes nothing.
    pub(super) fn methods_answer(&mut self, outcome: Result<Answer, Failure>) {
        let Some(lookup) = self.lookup.take() else { return };
        let Ok(Answer::SignInMethods(methods)) = outcome else { return };
        if tenant_name(&self.tenant).as_deref() == Some(lookup.tenant.as_str()) {
            self.known = Some(Known { tenant: lookup.tenant, methods });
        }
    }

    /// Sends the form, with the password or through the provider. The password leaves the
    /// shell with the request, or is dropped (as the view drops it) for the provider.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let ask = match action {
            Action::SignIn => {
                let credentials = self.credentials().ok_or(CommandError::NotAvailable(action))?;
                self.status.notice = None;
                Ask::new(Purpose::SignIn, Request::SignIn(credentials))
            }
            Action::SignInWithProvider => {
                let tenant = self
                    .provider()
                    .filter(|(_, provider)| matches!(provider.kind, SignInProviderKind::Browser))
                    .and_then(|_| tenant_name(&self.tenant))
                    .ok_or(CommandError::NotAvailable(action))?;
                self.status.info(text::PROVIDER_WAITING);
                Ask::new(Purpose::ProviderSignIn, Request::ProviderSignIn { tenant })
            }
            Action::SignInWithDirectory => {
                let credentials = self
                    .directory_credentials()
                    .filter(|_| self.has_directory())
                    .ok_or(CommandError::NotAvailable(action))?;
                self.status.notice = None;
                Ask::new(Purpose::DirectorySignIn, Request::DirectorySignIn(credentials))
            }
            _ => return Err(CommandError::NotAvailable(action)),
        };
        self.password.0 = Value::Null;
        Ok(Next::Stay(Some(ask)))
    }

    /// Gives up the sign-in through the provider the form waits for: the form stops waiting, so
    /// its answer is dropped. The number of the request given up, if one was out.
    pub(super) fn cancel(&mut self) -> Option<RequestId> {
        if !self.waiting_for_browser() {
            return None;
        }
        let waiting = self.status.waiting.take()?;
        self.status.notice = None;
        Some(waiting.id)
    }

    /// Reads the answer to a sign-in or the sign-out.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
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
