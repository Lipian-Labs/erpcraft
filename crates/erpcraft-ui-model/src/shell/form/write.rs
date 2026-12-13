// SPDX-License-Identifier: AGPL-3.0-only
//! A form's writes: the save and delete requests (addressed by id, stating the version read),
//! their outcomes, a write refused because the record changed since it was read, and a write
//! whose outcome is not known, which Retry sends again exactly.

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
    /// stored or single record's write states the version it was read at.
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
                let changes = self.changes(description);
                Request::Update { path, record: self.record_target()?, changes, expect }
            }
            Target::Single => {
                let mut body = self.loaded.clone().unwrap_or_default();
                body.extend(self.changes(description));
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

    /// The outcome of a save or delete.
    pub(super) fn write_answered(
        &mut self,
        purpose: Purpose,
        outcome: Result<Answer, Failure>,
    ) -> Next {
        let sent = self.sent.take();
        let seen = std::mem::take(&mut self.seen);
        match (purpose, outcome) {
            (Purpose::Save, Ok(Answer::Record { record, version })) => {
                self.saved(record, version, &seen)
            }
            (Purpose::Delete, Ok(Answer::Done)) => {
                self.unknown = None;
                self.leave(text::DELETED, NoticeLevel::Info)
            }
            (purpose, Err(Failure::Refused(error))) => {
                self.unknown = None;
                self.refused_write(purpose, &error)
            }
            (_, Err(Failure::OutcomeUnknown)) => {
                self.outcome_unknown(sent);
                Next::Stay(None)
            }
            (_, Err(Failure::Unreachable)) if self.unknown.is_some() => {
                // The retry was not sent: the first attempt's outcome is still not known.
                self.status.error(text::RETRY_NOT_SENT);
                Next::Stay(None)
            }
            (_, outcome) => {
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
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
    /// in it, so the record is then read again; so is one `seen` to another record while the
    /// save was out, if the answer shows it was this one.
    fn saved(
        &mut self,
        record: RecordBody,
        version: Option<RecordVersion>,
        seen: &SeenChanges,
    ) -> Next {
        let id = record.get(super::ID_KEY).and_then(Value::as_i64);
        if seen.any_about(id, record.get(NAME_KEY).and_then(Value::as_str)) {
            self.stale = true;
        }
        self.unknown = None;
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
            self.unknown =
                Some(UnknownWrite { purpose: sent.purpose, request: sent.request, first });
        }
        self.touched = true;
        self.status.error(text::OUTCOME_UNKNOWN);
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
