// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's screens as data.
//!
//! [`Shell`] is the whole application's state: which screen is open and what it holds. It draws
//! nothing and talks to nobody. Three things go in and out:
//!
//! - [`Shell::snapshot`] gives a [`Snapshot`]: everything the open screen shows (its title, its
//!   fields with their values and states, its rows, the actions allowed now). A drawing layer
//!   paints it; a test, an accessibility layer or an agent reads it.
//! - [`Shell::dispatch`] takes a [`Command`]: what a user can do (type into a field, press an
//!   action, open a row). Buttons, the keyboard and an outside caller all send the same commands.
//! - Both `dispatch` and [`Shell::handle`] return [`Effect`]s: the requests the shell wants made
//!   (sign in, load a page, save a record). Whoever runs the shell makes them, with
//!   `erpcraft-client`, and gives each outcome back as an [`Event`] through `handle`.
//!
//! So the shell is a pure state machine: the same commands and events always give the same
//! snapshots and effects, on the desktop, in the browser and in a test with no window.
//!
//! The types in this file are the seam between the model and whatever draws it; the state
//! machine itself lives in the modules beside it.

use erpcraft_api::{ApiError, FieldKind, RecordTypeDescription, RecordTypeSummary};
/// How a tenant signs in, and why a sign-in through its provider came back without a code.
/// Re-exported from `erpcraft-api`.
pub use erpcraft_api::{ProviderSignInError, SignInMethods, SignInProvider, SignInProviderKind};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod shell;

/// A stored record's version, as the server sends it (`ETag`) and a write states it
/// (`If-Match`). Re-exported from `erpcraft-api`.
pub use erpcraft_api::RecordVersion;
pub use shell::Shell;

/// A record's body: a JSON object, its fields as its record type defines them.
pub type RecordBody = Map<String, Value>;

/// Which screen is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "screen", rename_all = "snake_case")]
pub enum Route {
    /// The sign-in form.
    SignIn,
    /// The record types the user may see: the shell's home.
    Home,
    /// The list of one record type's records.
    List {
        /// The record type's name (`company`).
        record_type: String,
    },
    /// One record's form.
    Form {
        /// The record type's name.
        record_type: String,
        /// The record's name, or `None` for a record being created and for a single record
        /// type's one record, which has no name.
        name: Option<String>,
    },
}

/// Everything the open screen shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The screen.
    pub route: Route,
    /// Its title, as a window or a page would show it.
    pub title: String,
    /// True while a request the screen is waiting for is out; inputs are then not taken.
    pub busy: bool,
    /// What the screen has to tell the user (a refusal, a saved notice), if anything.
    pub notice: Option<Notice>,
    /// The inputs, in order: the sign-in form's, or a record form's by section.
    pub sections: Vec<SectionState>,
    /// The rows, on a screen that lists something.
    pub table: Option<TableState>,
    /// What can be done now, in the order a toolbar would show it.
    pub actions: Vec<ActionState>,
}

/// A message to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// How it should be shown.
    pub level: NoticeLevel,
    /// The text, safe to show.
    pub text: String,
}

/// How serious a [`Notice`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    /// Something worked.
    Info,
    /// Something was refused or failed.
    Error,
}

/// A group of inputs under one heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionState {
    /// The heading, if the section has one.
    pub label: Option<String>,
    /// The inputs.
    pub fields: Vec<FieldState>,
}

/// One input and what it holds now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldState {
    /// The field's name: what [`Command::SetField`] names.
    pub name: String,
    /// Its label.
    pub label: String,
    /// Its type, so the drawing layer picks the input and formats the value.
    pub kind: FieldKind,
    /// Its value: exactly what [`Command::SetField`] last put there, else the value the record
    /// holds (`null` when empty). A value the field's type does not take is still shown, with
    /// `error` saying why. A secret is never put here: a password field's value is always
    /// `null` in a snapshot.
    pub value: Value,
    /// Whether it must be filled before the form can be saved.
    pub required: bool,
    /// Whether the user may not change it (the record type says so, or the user's rights do).
    pub read_only: bool,
    /// Whether its text must not be shown as typed (a password).
    pub secret: bool,
    /// What is wrong with its value, if the form or the server said so. A form is not saved
    /// while a value it holds fails its field's type.
    pub error: Option<String>,
}

/// The rows of a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableState {
    /// The columns.
    pub columns: Vec<ColumnState>,
    /// The rows loaded so far, in the server's order.
    pub rows: Vec<RowState>,
    /// Whether the server has more rows than are loaded.
    pub has_more: bool,
    /// Which of loading, empty, rows or failed the table is in. A drawing layer says the list
    /// is empty only for [`TableContent::Empty`], never while the rows are still coming.
    pub content: TableContent,
}

/// What a [`TableState`] has to show, so a list still loading is not taken for an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableContent {
    /// No rows, and no load of them has finished since they were last asked for: the first
    /// load, or a reload of a list that had none. The screen is `busy` meanwhile.
    Loading,
    /// The last load finished and gave no rows (or the last row was deleted since).
    Empty,
    /// `rows` holds rows to show, whether or not a reload is out or the last one failed.
    Rows,
    /// No rows, and the last load of them failed; the notice says why.
    Failed,
}

/// A column of a [`TableState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnState {
    /// The field the column shows.
    pub field: String,
    /// Its heading.
    pub label: String,
    /// Its type.
    pub kind: FieldKind,
}

/// A row of a [`TableState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowState {
    /// What [`Command::OpenRow`] names: a record's name, or a record type's on the home screen.
    pub key: String,
    /// The cells, one per column, in the columns' order.
    pub cells: Vec<Value>,
}

/// Something that can be done on the open screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionState {
    /// The action.
    pub action: Action,
    /// Its label.
    pub label: String,
    /// False when it is shown but cannot be used now (nothing changed, a request is out).
    pub enabled: bool,
}

/// The actions screens offer. A screen lists the ones it has in [`Snapshot::actions`].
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
    /// Drop the form's unsaved changes.
    Discard,
    /// Delete the form's record.
    Delete,
    /// Send again a save or delete whose outcome is not known ([`Failure::OutcomeUnknown`]):
    /// the same request, marked as a repeat of the first attempt ([`Effect::retry_of`]).
    Retry,
    /// Sign in through the tenant's provider, in the system browser. Its label names the
    /// provider ("Sign in with Contoso").
    SignInWithProvider,
    /// Stop waiting for the browser: the sign-in through the provider is given up.
    Cancel,
    /// Sign in with the tenant's LDAP directory, with the form's user name and password; no
    /// browser. Its label names the directory ("Sign in with Contoso"). Enter on the sign-in
    /// form does this action when the form offers it enabled.
    SignInWithDirectory,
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

/// A request the shell wants made. Each carries a [`RequestId`] its [`Event`] gives back, so an
/// answer that comes after the user moved on is told apart and dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// The request's number: its answer comes back under it, a retry's too.
    pub id: RequestId,
    /// What to do.
    pub request: Request,
    /// For [`Action::Retry`]: the number of the first attempt of this same write, whose outcome
    /// was not known. The request is exactly that attempt's; whoever runs the shell sends it
    /// with the first attempt's idempotency key, so a server that applied it answers with the
    /// stored result instead of applying it twice. `None` for every other request.
    ///
    /// The key must be kept until the write is settled. These answers to a retry settle
    /// nothing, so the form may retry again with the same key: `Failure::Unreachable`,
    /// `Failure::OutcomeUnknown`, and `Failure::Refused` with `ErrorCode::RateLimited`. When the
    /// key can no longer be used, answer the retry with [`Failure::CannotRetry`].
    pub retry_of: Option<RequestId>,
}

/// The number of a request, unique within one [`Shell`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RequestId(pub u64);

/// What the sign-in form sends. `Debug` never prints the password or the code, and the type has
/// no serde form, so it cannot be written anywhere by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    /// The tenant's name, without white space at either end.
    pub tenant: String,
    /// The email as typed.
    pub email: String,
    /// The password as typed.
    pub password: String,
    /// The second factor's code (from the authenticator app, or a recovery code), without white
    /// space at either end: `None` until the server answers `SECOND_FACTOR_REQUIRED`, then the
    /// same sign-in is sent again with it.
    pub code: Option<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Credentials")
            .field("tenant", &self.tenant)
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

/// How a request names a stored record: by its numeric id once the form has read it (a name can
/// be reused or changed, an id cannot), by name before that.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RecordTarget {
    /// `/api/v1/<path>/by-id/<id>`: the body's `"id"`.
    Id(i64),
    /// `/api/v1/<path>/<name>`.
    Name(String),
}

/// What an [`Effect`] asks for. Every one maps to one call of `erpcraft-client`.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Sign in. The password is in the request; the sign-in form keeps a copy, never shown,
    /// only until the answer comes and then while it asks for a second factor's code
    /// (`ErrorCode::SecondFactorRequired`), which it sends in the same request again.
    SignIn(Credentials),
    /// Which ways a tenant signs in: answered with [`Answer::SignInMethods`]. Asked while the
    /// user goes on typing; the screen does not wait for it.
    SignInMethods {
        /// The tenant's name, as the sign-in form would send it.
        tenant: String,
    },
    /// The whole sign-in through the tenant's provider: start it, open the system browser,
    /// wait for the browser to come back, exchange its code for a session. Answered with
    /// [`Answer::SignedIn`], or [`Failure::Provider`] with the word the browser brought back.
    ProviderSignIn {
        /// The tenant's name.
        tenant: String,
    },
    /// Sign in with the tenant's directory: the form's tenant, its second field (the directory
    /// user name, or an email, as typed: the `email` field here) and its password. Answered with
    /// [`Answer::SignedIn`], or [`Failure::Refused`] with the server's code: `UNAUTHENTICATED`,
    /// `FORBIDDEN` (the account goes with no user), `NOT_FOUND`, `RATE_LIMITED`, `UNAVAILABLE`,
    /// and for a person with two-factor sign-in on `SECOND_FACTOR_REQUIRED` and
    /// `SECOND_FACTOR_INVALID`, as for [`Request::SignIn`].
    DirectorySignIn(Credentials),
    /// Give up the [`Request::ProviderSignIn`] numbered `sign_in`: stop waiting for the
    /// browser, exchange no code, and end a session its exchange may already have made. The
    /// screen has stopped waiting for it already, so its answer, and this one's, are dropped.
    CancelProviderSignIn {
        /// The number of the sign-in to give up.
        sign_in: RequestId,
    },
    /// End the session.
    SignOut,
    /// The record types the user may see.
    RecordTypes,
    /// One record type's description.
    Describe {
        /// The record type's name.
        record_type: String,
    },
    /// A page of a record type's records.
    List {
        /// The record type's API path segment (`companies`).
        path: String,
        /// Where the page starts: the cursor of the page before, or `None` for the first.
        cursor: Option<String>,
    },
    /// One record. Answered with [`Answer::Record`] and the record's version.
    Read {
        /// The record type's API path segment.
        path: String,
        /// The record: by name when a list row is first opened, by id after.
        record: RecordTarget,
    },
    /// A single record type's one record (it has no name).
    ReadSingle {
        /// The record type's API path segment (`tenant-settings`).
        path: String,
    },
    /// Replace a single record type's one record with `body` (single record types are written
    /// whole, with `PUT`).
    ReplaceSingle {
        /// The record type's API path segment.
        path: String,
        /// The whole record: the one loaded, with the user's changes.
        body: RecordBody,
        /// The version the record must still have (`If-Match`), or `None` to write unchecked
        /// (the server sent none).
        expect: Option<RecordVersion>,
    },
    /// Create a record.
    Create {
        /// The record type's API path segment.
        path: String,
        /// The new record's body.
        body: RecordBody,
    },
    /// Change a record: only the fields in `changes` (`PATCH`).
    Update {
        /// The record type's API path segment.
        path: String,
        /// The record, by id when the form knows it.
        record: RecordTarget,
        /// The changed fields and their new values.
        changes: RecordBody,
        /// The version the record must still have (`If-Match`), or `None` to write unchecked.
        expect: Option<RecordVersion>,
    },
    /// Delete a record.
    Delete {
        /// The record type's API path segment.
        path: String,
        /// The record, by id when the form knows it.
        record: RecordTarget,
        /// The version the record must still have (`If-Match`), or `None` to delete unchecked.
        expect: Option<RecordVersion>,
    },
}

/// The outcome of an [`Effect`], or something the server told the shell unasked.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A request came back.
    Answered {
        /// The request's number, from its [`Effect`].
        id: RequestId,
        /// What came back.
        outcome: Result<Answer, Failure>,
    },
    /// The change feed says a record changed.
    Changed {
        /// The record type's name.
        record_type: String,
        /// The record's numeric id, when the feed gives it (a single record has none). A form
        /// that knows its record's id matches changes by it, else by name.
        id: Option<i64>,
        /// The record's name.
        name: String,
        /// What happened to it.
        change: ChangeKind,
    },
    /// The change feed lost track (it could not replay what was missed): any record may have
    /// changed. Every screen, open or in the history, counts itself out of date.
    Reset,
}

/// What a successful request gave, one variant per [`Request`] that gives something.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// [`Request::SignIn`], [`Request::ProviderSignIn`] or [`Request::DirectorySignIn`] worked.
    /// The tokens stay with the
    /// client: the shell never sees them.
    SignedIn,
    /// [`Request::SignInMethods`].
    SignInMethods(SignInMethods),
    /// [`Request::Delete`]: done, nothing to show.
    Done,
    /// [`Request::SignOut`]: the session is forgotten here; `revoked` says whether the server
    /// confirmed it ended it (`false` when the request was not sent or not answered: the
    /// session then ends by itself when its tokens expire).
    SessionEnded {
        /// The server answered that the session is revoked.
        revoked: bool,
    },
    /// [`Request::RecordTypes`].
    RecordTypes(Vec<RecordTypeSummary>),
    /// [`Request::Describe`].
    Described(Box<RecordTypeDescription>),
    /// [`Request::List`].
    Page {
        /// The records.
        records: Vec<RecordBody>,
        /// The next page's cursor, or `None` on the last page.
        cursor: Option<String>,
    },
    /// [`Request::Read`], [`Request::ReadSingle`], [`Request::Create`], [`Request::Update`],
    /// [`Request::ReplaceSingle`]: the record as it is now, with its version.
    Record {
        /// The record's body (`"id"` and `"name"` included, for a stored record).
        record: RecordBody,
        /// Its version, from the answer's `ETag`; `None` when the server sent none.
        version: Option<RecordVersion>,
    },
}

/// A request that did not work.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The server answered with an error: its code, a message safe to show, and the fields.
    Refused(ApiError),
    /// The session is over (the tokens were refused and could not be refreshed).
    SignedOut,
    /// The request was certainly not applied: it could not be sent, or (for a read, a list or
    /// a description, which change nothing) its answer did not come or could not be read.
    Unreachable,
    /// A write ([`Request::Create`], [`Request::Update`], [`Request::ReplaceSingle`],
    /// [`Request::Delete`]) may have been applied: it was sent, but its answer was lost or
    /// could not be read. The form offers [`Action::Retry`].
    OutcomeUnknown,
    /// Only ever the answer to a retry ([`Effect::retry_of`] is `Some`): the first attempt can
    /// no longer be repeated safely (its idempotency key is gone, or older than the server's
    /// replay window), so it was not sent. The write's outcome stays not known; the form stops
    /// offering Retry and tells the user to check whether the change is there.
    CannotRetry,
    /// [`Request::ProviderSignIn`]: the browser came back without a code, for this reason; or
    /// the sign-in was given up after too long ([`ProviderSignInError::Expired`]).
    Provider(ProviderSignInError),
    /// [`Request::ProviderSignIn`]: the system browser could not be opened.
    BrowserNotOpened,
}

/// What a change-feed event says happened to a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// It was created.
    Created,
    /// It was changed.
    Updated,
    /// It was deleted.
    Deleted,
}
