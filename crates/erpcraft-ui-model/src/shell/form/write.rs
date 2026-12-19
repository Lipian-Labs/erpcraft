// SPDX-License-Identifier: AGPL-3.0-only
//! A form's writes: the save and delete requests (addressed by id, stating the version read),
//! their outcomes, a write refused because the record changed since it was read, and a write
//! whose outcome is not known, which Retry sends again exactly.
//!
//! A stored or single record's save sends back the link ids the record was read with, for the
//! links it sends unchanged (`links`).
//!
//! A logical write runs from its first attempt until it resolves: an answer that settles it
//! (success, or a refusal that stopped it), or the user giving it up. An answer to a retry that
//! says nothing of the first attempt (`Unreachable`, a rate limit, `CannotRetry`, `NotSent`)
//! settles nothing. A retry the runner refused before sending (`NotSent`) leaves the write not
//! known, with its key and Retry, while the same refusal of a first attempt settles it.

use erpcraft_api::{ApiError, ErrorCode};
use serde_json::Value;

use crate::{Answer, Failure, Notice, NoticeLevel, RecordBody, RecordVersion, Request};

use super::super::form_layout::{find_field, is_read_only, visible_fields};
use super::super::list::NAME_KEY;
use super::super::screen::{Arrival, Next};
use super::super::status::{Ask, Purpose};
use super::super::text;
use super::feed::SeenChanges;
use super::{FormScreen, SentWrite, Target, UnknownWrite};

impl FormScreen {
    /// A new record: every field the user can fill. A stored one: only the changed fields. A
    /// single record type's record is replaced whole: the loaded record with the edits. A
    /// stored or single record's write states the version it was read at, and carries the
    /// `_links` entries the record was read with for the links it sends unchanged.
    pub(super) fn save_ask(&mut self) -> Option<Ask> {
        let description = self.description.as_deref()?;
        let path = description.path.clone();
        let expect = self.version.clone();
        let request = match &self.target {
            Target::New => {
                let may_change = self.may_change(description);
                let body = visible_fields(description)
                    .filter(|field| !is_read_only(description, field, may_change))
                    .map(|field| (field.name.clone(), self.saved_value(field)))
                    .collect();
                Request::Create { path, body }
            }
            Target::Existing(_) => {
                let changes = self.with_read_links(self.changes(description));
                Request::Update { path, record: self.record_target()?, changes, expect }
            }
            Target::Single => {
                let mut body = self.loaded.clone().unwrap_or_default();
                body.extend(self.changes(description));
                let body = self.with_read_links(body);
                Request::ReplaceSingle { path, body, expect }
            }
        };
        Some(self.send(Purpose::Save, request))
    }

    /// The stored record deleted, if it is unchanged since it was read.
    pub(super) fn delete_ask(&mut self) -> Option<Ask> {
        let path = self.description.as_ref()?.path.clone();
        let request =
            Request::Delete { path, record: self.record_target()?, expect: self.version.clone() };
        Some(self.send(Purpose::Delete, request))
    }

    /// The write whose outcome is not known, sent again exactly, as a repeat of its first
    /// attempt.
    pub(super) fn retry_ask(&mut self) -> Option<Ask> {
        let unknown = self.unknown.as_ref()?;
        let (purpose, request, first) = (unknown.purpose, unknown.request.clone(), unknown.first);
        self.sent = Some(SentWrite { purpose, request: request.clone(), first: Some(first) });
        Some(Ask::retry(purpose, request, first))
    }

    /// The outcome of a save or delete. A first attempt refused before sending
    /// ([`Failure::NotSent`]) is refused as by the server: nothing was applied.
    pub(super) fn write_answered(
        &mut self,
        purpose: Purpose,
        outcome: Result<Answer, Failure>,
    ) -> Next {
        let sent = self.sent.take();
        let retry = sent.as_ref().is_some_and(|sent| sent.first.is_some());
        if retry && leaves_unknown(&outcome) {
            return self.retry_unsettled(outcome);
        }
        match (purpose, outcome) {
            (Purpose::Save, Ok(Answer::Record { record, version })) => {
                // A retry's answer may be the one stored for the first attempt, older than the
                // record now is: it is read again.
                self.stale |= retry;
                self.saved(record, version)
            }
            (Purpose::Delete, Ok(Answer::Done)) => {
                self.settle();
                self.leave(text::DELETED, NoticeLevel::Info)
            }
            (purpose, Err(Failure::Refused(error) | Failure::NotSent(error))) => {
                self.settle();
                self.refused_write(purpose, &error)
            }
            (_, Err(Failure::OutcomeUnknown)) => {
                self.outcome_unknown(sent);
                Next::Stay(None)
            }
            (_, outcome) => {
                // A first attempt that failed this way was not applied. An answer of the wrong
                // kind to a retry tells nothing of the first attempt, which stays not known.
                if !retry {
                    self.settle();
                }
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// A retry was answered with something that says nothing of the first attempt, which stays
    /// not known: not sent (`Unreachable`), stopped by a rate limit before the record was
    /// touched (the server's message is shown), refused before sending (`NotSent`: why, then
    /// that the write is still not known), or no longer repeatable (`CannotRetry`: Retry goes).
    fn retry_unsettled(&mut self, outcome: Result<Answer, Failure>) -> Next {
        match outcome {
            Err(Failure::CannotRetry) => {
                if let Some(unknown) = &mut self.unknown {
                    unknown.retryable = false;
                }
                let notice = self.unknown_notice();
                self.status.error(notice);
            }
            Err(Failure::Refused(error)) => self.status.error(error.message),
            Err(Failure::RefusedUnknown(message)) => self.status.error(message),
            Err(Failure::NotSent(error)) => {
                let notice = format!("{} {}", error.message, self.unknown_notice());
                self.status.error(notice);
            }
            _ => self.status.error(text::RETRY_NOT_SENT),
        }
        Next::Stay(None)
    }

    /// The logical write resolved without a record to show: nothing is not known any more,
    /// the changes seen for it are forgotten, and a new record's form forgets a reset kept for
    /// its create.
    fn settle(&mut self) {
        self.unknown = None;
        self.seen = SeenChanges::default();
        if self.target == Target::New {
            self.stale = false;
        }
    }

    /// The notice for a write whose outcome is not known, by what it was and whether it may be
    /// sent again.
    fn unknown_notice(&self) -> &'static str {
        let retryable = self.unknown.as_ref().is_none_or(|unknown| unknown.retryable);
        let deleting = self.unknown.as_ref().is_some_and(|u| u.purpose == Purpose::Delete);
        match (self.target == Target::New, retryable) {
            (true, true) => text::OUTCOME_UNKNOWN_NEW,
            (true, false) => text::CANNOT_RETRY_NEW,
            (false, false) => text::CANNOT_RETRY,
            (false, true) if deleting => text::OUTCOME_UNKNOWN_DELETE,
            (false, true) => text::OUTCOME_UNKNOWN,
        }
    }

    /// Goes back to the screen before, which shows `message`; a stored record's row goes from the
    /// list behind.
    pub(super) fn leave(&mut self, message: &str, level: NoticeLevel) -> Next {
        self.touched = true;
        let removed = self.record_name().map(str::to_owned);
        Next::Leave(Arrival { notice: Some(Notice { level, text: message.to_owned() }), removed })
    }

    /// Keeps `request` as the write out, and asks for it.
    fn send(&mut self, purpose: Purpose, request: Request) -> Ask {
        self.sent = Some(SentWrite { purpose, request: request.clone(), first: None });
        Ask::new(purpose, request)
    }

    /// The save went through: the form shows the record as stored, under the name, id and
    /// version it came back with. A change the feed announced before the answer came may not be
    /// in it, so the record is then read again; so is one seen to another record while the
    /// save was out or not known, if the answer shows it was this one.
    fn saved(&mut self, record: RecordBody, version: Option<RecordVersion>) -> Next {
        let id = record.get(super::ID_KEY).and_then(Value::as_i64);
        if self.seen.any_about(id, record.get(NAME_KEY).and_then(Value::as_str)) {
            self.stale = true;
        }
        self.unknown = None;
        self.seen = SeenChanges::default();
        self.drafts.clear();
        self.take_record(record, version);
        self.errors.clear();
        self.touched = true;
        self.status.info(text::SAVED);
        Next::Stay(self.refresh_if_stale())
    }

    /// The write was refused. If the record changed since it was read, the drafts are kept and
    /// the record is read again under them, to be saved again on the new version; any other
    /// refusal of a save shows on the fields.
    fn refused_write(&mut self, purpose: Purpose, error: &ApiError) -> Next {
        if error.code == ErrorCode::PreconditionFailed {
            self.stale = true;
            // Save and Delete wait until the new version has been read.
            self.read_owed = true;
            let notice = if purpose == Purpose::Delete {
                text::DELETE_CONFLICT
            } else {
                text::SAVE_CONFLICT
            };
            self.status.error(notice);
            // Read now, drafts or not: the answer puts them on top of the new version.
            return Next::Stay(self.read());
        }
        if purpose == Purpose::Save {
            self.refused(error);
        } else {
            self.status.error(error.message.clone());
        }
        Next::Stay(None)
    }

    /// The write's answer was lost: it may have been applied. The fields go read-only and
    /// Retry sends the same request again, pointing at the first attempt. The list behind loads
    /// again either way.
    fn outcome_unknown(&mut self, sent: Option<SentWrite>) {
        let first = sent.as_ref().and_then(|sent| sent.first).or(self.status.last_answered);
        if let (Some(sent), Some(first)) = (sent, first) {
            let (purpose, request) = (sent.purpose, sent.request);
            let unknown =
                UnknownWrite { purpose, request, first, retryable: true, giving_up: false };
            self.unknown = Some(unknown);
        }
        self.touched = true;
        let notice = self.unknown_notice();
        self.status.error(notice);
    }

    /// The save was refused: each field the server named gets its issue (a child row's field
    /// goes on its grid, `roles[0].role` on `roles`), the message goes in the notice with any
    /// issue no visible field can show.
    fn refused(&mut self, error: &ApiError) {
        let mut notice = error.message.clone();
        for detail in &error.details {
            let top = detail.field.split(['[', '.']).next().unwrap_or(detail.field.as_str());
            let shown = self.description.as_deref().and_then(|d| find_field(d, top)).is_some();
            if !shown {
                notice.push_str(&format!(" {}: {}", detail.field, detail.issue));
                continue;
            }
            let issue = if top == detail.field {
                detail.issue.clone()
            } else {
                format!("{}: {}", detail.field, detail.issue)
            };
            self.errors
                .entry(top.to_owned())
                .and_modify(|known| known.push_str(&format!("; {issue}")))
                .or_insert(issue);
        }
        self.status.error(notice);
    }
}

/// Whether `outcome`, as the answer to a retry, leaves the first attempt not known. The shell
/// uses it too, for a retry whose form was left before its answer came.
pub(in super::super) fn leaves_unknown(outcome: &Result<Answer, Failure>) -> bool {
    match outcome {
        // A refusal this build cannot read says nothing it can trust about the first attempt;
        // nor does a retry the runner refused before sending, whatever its reason.
        Err(
            Failure::Unreachable
            | Failure::CannotRetry
            | Failure::RefusedUnknown(_)
            | Failure::NotSent(_),
        ) => true,
        // A rate limit, or a factor the organisation requires and the person has not set up,
        // stops the retry before the record or its stored answer is looked at.
        Err(Failure::Refused(error)) => {
            matches!(error.code, ErrorCode::RateLimited | ErrorCode::SecondFactorSetupRequired)
        }
        // The provider's failures answer only a sign-in, never a retry.
        Ok(_)
        | Err(
            Failure::SignedOut
            | Failure::OutcomeUnknown
            | Failure::Provider(_)
            | Failure::BrowserNotOpened,
        ) => false,
    }
}
