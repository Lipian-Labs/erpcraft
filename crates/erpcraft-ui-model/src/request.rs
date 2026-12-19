// SPDX-License-Identifier: AGPL-3.0-only
//! The requests the shell wants made ([`Effect`], [`Request`]) and what comes back ([`Event`],
//! [`Answer`], [`Failure`]).

use erpcraft_api::{ApiError, RecordTypeDescription, RecordTypeSummary};
use serde::{Deserialize, Serialize};

use crate::{
    OneTimeCode, ProviderSignInError, RecordBody, RecordVersion, RecoveryCodeList, SetUpProof,
    SignInMethods, TwoFactorConfirm, TwoFactorSecret, TwoFactorStatus,
};

/// A request the shell wants made. Each carries a [`RequestId`] its [`Event`] gives back, so an
/// answer that comes after the user moved on is told apart and dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// The request's number: its answer comes back under it, a retry's too.
    pub id: RequestId,
    /// What to do.
    pub request: Request,
    /// For [`Action::Retry`](crate::Action::Retry): the number of the first attempt of this same
    /// write, whose outcome was not known. The request is exactly that attempt's; whoever runs
    /// the shell sends it with the first attempt's idempotency key, so a server that applied it
    /// answers with the stored result instead of applying it twice. `None` for every other
    /// request, the two-factor ones included: they are never retried.
    ///
    /// The key must be kept until the write is settled. These answers to a retry settle
    /// nothing, so the form may retry again with the same key: `Failure::Unreachable`,
    /// `Failure::OutcomeUnknown`, and `Failure::Refused` with `ErrorCode::RateLimited`. When the
    /// key can no longer be used, answer the retry with [`Failure::CannotRetry`].
    pub retry_of: Option<RequestId>,
}

/// The number of a request, unique within one [`Shell`](crate::Shell).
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
    /// The signed-in person's two-factor state: answered with [`Answer::TwoFactorStatus`].
    TwoFactorStatus,
    /// Start setting two-factor sign-in up: answered with [`Answer::TwoFactorSecret`]. A wrong
    /// password comes back as [`Failure::Refused`] with `UNAUTHENTICATED` (the session is fine).
    SetUpTwoFactor(SetUpProof),
    /// Turn two-factor sign-in on with the app's first code, naming the set-up it confirms:
    /// answered with [`Answer::RecoveryCodes`]. A set-up replaced meanwhile comes back as
    /// [`Failure::Refused`] with `CONFLICT` and a detail on `setup_id`.
    ConfirmTwoFactor(TwoFactorConfirm),
    /// Replace the recovery codes, with a code: answered with [`Answer::RecoveryCodes`].
    NewRecoveryCodes(OneTimeCode),
    /// Turn two-factor sign-in off, with a code: answered with [`Answer::Done`].
    TurnOffTwoFactor(OneTimeCode),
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
    /// [`Request::Delete`] or [`Request::TurnOffTwoFactor`]: done, nothing to show.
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
    /// [`Request::TwoFactorStatus`].
    TwoFactorStatus(TwoFactorStatus),
    /// [`Request::SetUpTwoFactor`]: the secret for the authenticator app.
    TwoFactorSecret(TwoFactorSecret),
    /// [`Request::ConfirmTwoFactor`] or [`Request::NewRecoveryCodes`]: the recovery codes, shown
    /// once.
    RecoveryCodes(RecoveryCodeList),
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
    /// could not be read. The form offers [`Action::Retry`](crate::Action::Retry). For one of
    /// the four two-factor changes ([`Request::SetUpTwoFactor`], [`Request::ConfirmTwoFactor`],
    /// [`Request::NewRecoveryCodes`], [`Request::TurnOffTwoFactor`]) it means the change may
    /// have been, or was, applied without its result arriving: the screen reads the status again
    /// and never sends the same code again.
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
    /// The server refused with an error code this build does not know (a newer server): its
    /// message, safe to show. Any request on any screen may be answered so, and every screen
    /// shows the message.
    RefusedUnknown(String),
    /// The runner refused the request before sending it, for this reason (a code and a message
    /// safe to show, as for [`Failure::Refused`]): nothing was sent this time. The desktop gives
    /// it for a write a link of which has no single id any more (the record's links changed
    /// while it was open). To a first attempt it is a refusal like [`Failure::Refused`]: the
    /// write was not applied, and it settles. To a retry ([`Effect::retry_of`] is `Some`) it
    /// says nothing of the first attempt, which may have been applied: the write stays not
    /// known, the runner keeps its idempotency key, and the form still offers Retry, with the
    /// message saying why this retry was not sent.
    NotSent(ApiError),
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
