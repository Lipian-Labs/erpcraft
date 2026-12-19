// SPDX-License-Identifier: AGPL-3.0-only
//! What every screen keeps besides its own data: the one request it waits for and its notice,
//! and, on a screen with a table, how far its rows have loaded.

use crate::{Answer, Failure, Notice, NoticeLevel, Request, RequestId, RowState, TableContent};

use super::text;

/// Why a screen made a request, so its answer is read the right way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// The sign-in form was sent.
    SignIn,
    /// A sign-in through the provider, waiting for the browser.
    ProviderSignIn,
    /// A sign-in with the directory's user name and password.
    DirectorySignIn,
    /// The session is being ended.
    SignOut,
    /// The home screen's record types.
    RecordTypes,
    /// The open record type's description.
    Describe,
    /// A list's first page, replacing its rows.
    FirstPage,
    /// A list's next page, added to its rows.
    NextPage,
    /// A form's record.
    Read,
    /// A form's create, update or replace.
    Save,
    /// A form's delete.
    Delete,
    /// The two-factor screen's status.
    TwoFactorStatus,
    /// The two-factor screen's start of a set-up.
    SetUpTwoFactor,
    /// The two-factor screen's confirm with the app's first code.
    ConfirmTwoFactor,
    /// The two-factor screen's new recovery codes.
    NewRecoveryCodes,
    /// The two-factor screen's turning the factor off.
    TurnOffTwoFactor,
}

/// A request a screen made, before the shell numbers it.
#[derive(Debug)]
pub(super) struct Ask {
    /// Why.
    pub(super) purpose: Purpose,
    /// What.
    pub(super) request: Request,
    /// The first attempt this repeats, for a retry of a write whose outcome is not known.
    pub(super) retry_of: Option<RequestId>,
}

impl Ask {
    /// A request made for `purpose`.
    pub(super) fn new(purpose: Purpose, request: Request) -> Self {
        Self { purpose, request, retry_of: None }
    }

    /// `request` sent again as a repeat of attempt `first`.
    pub(super) fn retry(purpose: Purpose, request: Request, first: RequestId) -> Self {
        Self { purpose, request, retry_of: Some(first) }
    }
}

/// The request a screen waits for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Waiting {
    /// Its number.
    pub(super) id: RequestId,
    /// Why it was made.
    pub(super) purpose: Purpose,
}

/// How far the rows of a screen with a table have loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RowsLoad {
    /// Asked for (or about to be), and no answer has come since.
    #[default]
    Pending,
    /// The last load gave its rows, possibly none.
    Done,
    /// The last load failed.
    Failed,
}

impl RowsLoad {
    /// What a table holding `rows` shows: its rows while it has any, else where the load stands.
    /// The one place that tells a list still loading from an empty or a failed one.
    pub(super) fn content(self, rows: &[RowState]) -> TableContent {
        if !rows.is_empty() {
            return TableContent::Rows;
        }
        match self {
            Self::Pending => TableContent::Loading,
            Self::Done => TableContent::Empty,
            Self::Failed => TableContent::Failed,
        }
    }
}

/// The request a screen waits for, if any, and what it has to tell the user.
#[derive(Debug, Default)]
pub(super) struct Status {
    /// The request out, if one is: the screen is busy while it is.
    pub(super) waiting: Option<Waiting>,
    /// The message shown.
    pub(super) notice: Option<Notice>,
    /// The request last answered: a write whose outcome is not known is retried as a repeat of
    /// it.
    pub(super) last_answered: Option<RequestId>,
}

impl Status {
    /// Whether a request is out.
    pub(super) fn busy(&self) -> bool {
        self.waiting.is_some()
    }

    /// The purpose of request `id` if it is the one waited for, which is then no longer waited
    /// for; `None` for any other answer, which the screen then ignores.
    pub(super) fn take_answer(&mut self, id: RequestId) -> Option<Purpose> {
        let waiting = self.waiting.filter(|waiting| waiting.id == id)?;
        self.waiting = None;
        self.last_answered = Some(id);
        Some(waiting.purpose)
    }

    /// Shows `text` as a refusal or failure.
    pub(super) fn error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { level: NoticeLevel::Error, text: text.into() });
    }

    /// Shows `text` as something that worked.
    pub(super) fn info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice { level: NoticeLevel::Info, text: text.into() });
    }

    /// Shows what went wrong with a request: the server's message, or why there was none.
    pub(super) fn failed(&mut self, failure: &Failure) {
        match failure {
            Failure::Refused(error) | Failure::NotSent(error) => self.error(error.message.clone()),
            Failure::SignedOut => self.error(text::SESSION_ENDED),
            Failure::Unreachable => self.error(text::UNREACHABLE),
            Failure::OutcomeUnknown => self.error(text::OUTCOME_UNKNOWN),
            Failure::CannotRetry => self.error(text::CANNOT_RETRY),
            Failure::Provider(error) => self.error(text::provider_error(*error)),
            Failure::BrowserNotOpened => self.error(text::BROWSER_NOT_OPENED),
            Failure::RefusedUnknown(message) => self.error(message.clone()),
        }
    }

    /// Shows the failure of `outcome`, or, for an answer of the wrong kind, that the answer could
    /// not be understood.
    pub(super) fn unexpected(&mut self, outcome: &Result<Answer, Failure>) {
        match outcome {
            Err(failure) => self.failed(failure),
            Ok(_) => self.error(text::UNEXPECTED),
        }
    }
}
