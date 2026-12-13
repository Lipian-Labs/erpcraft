// SPDX-License-Identifier: AGPL-3.0-only
//! One record's form: its description's form view filled with the record (or empty for a new
//! one), the user's drafts kept apart from the values loaded. A draft is exactly what was last
//! sent to a field, valid or not; a save sends only the valid drafts that change something, is
//! held back while any draft fails its field's type, and Discard brings the loaded values back.

use std::collections::BTreeMap;
use std::sync::Arc;

use erpcraft_api::{ApiError, FormField, RecordTypeDescription, RecordTypeSummary};
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, ChangeKind, CommandError, Failure, FieldState, Notice,
    NoticeLevel, RecordBody, Request, RequestId, Route, SectionState, Snapshot,
};

use super::form_layout::{
    blank_record, find_field, is_read_only, is_visible, required_filled, visible_fields,
};
use super::list::NAME_KEY;
use super::offer::{effective, offer};
use super::screen::{Arrival, Change, Next};
use super::status::{Ask, Purpose, Status};
use super::text;
use super::value_check::{Issue, check};

/// Which record a form holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// A record not yet created.
    New,
    /// A stored record, by name.
    Existing(String),
    /// A single record type's one record, which has no name.
    Single,
}

/// A form's state.
#[derive(Debug)]
pub(super) struct FormScreen {
    record_type: String,
    /// The record type's label, from the screen before, until the description comes.
    label: String,
    target: Target,
    description: Option<Arc<RecordTypeDescription>>,
    /// The record as last loaded or saved (a new record's starting values); `None` until read.
    loaded: Option<RecordBody>,
    /// What was last sent to each field the user changed, exactly, valid or not; never a value
    /// equal to the loaded one.
    drafts: RecordBody,
    /// What the server said is wrong, by field.
    errors: BTreeMap<String, String>,
    /// The record changed on the server since it was last asked for: it must be read again
    /// once nothing is out and nothing is drafted.
    stale: bool,
    /// A change was announced while a read was out: that read's answer may be older than the
    /// change, so the form stays stale after it.
    changed_while_reading: bool,
    /// A save or delete went through: the list behind must load again.
    touched: bool,
    pub(super) status: Status,
}

impl FormScreen {
    fn with(record_type: &str, label: &str, target: Target) -> Self {
        Self {
            record_type: record_type.to_owned(),
            label: label.to_owned(),
            target,
            description: None,
            loaded: None,
            drafts: RecordBody::new(),
            errors: BTreeMap::new(),
            stale: false,
            changed_while_reading: false,
            touched: false,
            status: Status::default(),
        }
    }

    /// A single record type's form, before its description has come.
    pub(super) fn single(summary: &RecordTypeSummary) -> Self {
        Self::with(&summary.name, &summary.label, Target::Single)
    }

    /// A stored record's form, before the record has been read.
    pub(super) fn existing(description: Arc<RecordTypeDescription>, name: &str) -> Self {
        let mut form =
            Self::with(&description.name, &description.label, Target::Existing(name.to_owned()));
        form.description = Some(description);
        form
    }

    /// An empty form for a new record.
    pub(super) fn new_record(description: Arc<RecordTypeDescription>) -> Self {
        let mut form = Self::with(&description.name, &description.label, Target::New);
        form.loaded = Some(blank_record(&description));
        form.description = Some(description);
        form
    }

    /// Whether a save or delete went through on this form.
    pub(super) fn touched(&self) -> bool {
        self.touched
    }

    /// The record type's name.
    pub(super) fn record_type(&self) -> &str {
        &self.record_type
    }

    /// The stored record's name, if the form holds one.
    pub(super) fn record_name(&self) -> Option<&str> {
        match &self.target {
            Target::Existing(name) => Some(name),
            Target::New | Target::Single => None,
        }
    }

    /// The save or delete the form waits for, if one is out.
    pub(super) fn pending_write(&self) -> Option<RequestId> {
        self.status
            .waiting
            .filter(|waiting| matches!(waiting.purpose, Purpose::Save | Purpose::Delete))
            .map(|waiting| waiting.id)
    }

    /// What the form shows. It has no fields until its description has come.
    pub(super) fn snapshot(&self) -> Snapshot {
        let name = match &self.target {
            Target::Existing(name) => Some(name.clone()),
            Target::New | Target::Single => None,
        };
        let sections = self.description.as_deref().map(|d| self.sections(d)).unwrap_or_default();
        Snapshot {
            route: Route::Form { record_type: self.record_type.clone(), name },
            title: self.title(),
            busy: self.status.busy(),
            notice: self.status.notice.clone(),
            sections,
            table: None,
            actions: self.actions(),
        }
    }

    /// Back, Reload, Save, Discard, Delete (only on a stored record, with the delete right),
    /// Sign out.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        let drafted = !self.drafts.is_empty();
        let description = self.description.as_deref();
        let may_reload = !drafted && (description.is_none() || self.target != Target::New);
        let may_save = description.is_some_and(|d| self.may_save(d));
        let mut actions = vec![
            offer(Action::Back, true, busy),
            offer(Action::Reload, may_reload, busy),
            offer(Action::Save, may_save, busy),
            offer(Action::Discard, drafted, busy),
        ];
        let may_delete = description.is_some_and(|d| effective(d.rights, d.owner_only).delete);
        if may_delete && matches!(self.target, Target::Existing(_)) {
            actions.push(offer(Action::Delete, self.loaded.is_some(), busy));
        }
        actions.push(offer(Action::SignOut, true, busy));
        actions
    }

    /// Keeps `value` as field `name`'s draft, exactly as sent, if the field is shown and the user
    /// may change it (the shell has already refused a value over the cap); whether its type takes it shows as the
    /// field's error. Back at the loaded value, the draft goes, and if that was the last one and
    /// the record changed on the server, it is read again.
    pub(super) fn set_field(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<Option<Ask>, CommandError> {
        let description =
            self.description.clone().ok_or_else(|| CommandError::NoSuchField(name.to_owned()))?;
        let field = find_field(&description, name)
            .ok_or_else(|| CommandError::NoSuchField(name.to_owned()))?;
        if is_read_only(&description, field, self.may_change(&description)) {
            return Err(CommandError::ReadOnly(name.to_owned()));
        }
        if value == self.loaded_value(name) {
            self.drafts.remove(name);
        } else {
            self.drafts.insert(name.to_owned(), value);
        }
        self.errors.remove(name);
        let ask = self.refresh_if_stale();
        if ask.is_some() {
            // The notice that the record changed is answered by reading it again.
            self.status.notice = None;
        }
        Ok(ask)
    }

    /// Reload, Save, Discard, Delete.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let ask = match action {
            Action::Reload => self.reload_ask(),
            Action::Save => self.save_ask(),
            Action::Discard => {
                self.drafts.clear();
                self.errors.clear();
                self.status.notice = None;
                // The loaded values are out of date if the record changed meanwhile.
                return Ok(Next::Stay(self.refresh_if_stale()));
            }
            Action::Delete => self.delete_ask(),
            _ => None,
        };
        let ask = ask.ok_or(CommandError::NotAvailable(action))?;
        self.errors.clear();
        self.status.notice = None;
        Ok(Next::Stay(Some(ask)))
    }

    /// Takes the description, the record, or the outcome of a save or delete.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match (purpose, outcome) {
            (Purpose::Describe, Ok(Answer::Described(description))) => {
                let description: Arc<RecordTypeDescription> = Arc::from(description);
                if self.target == Target::New {
                    self.loaded = Some(blank_record(&description));
                }
                self.description = Some(description);
                Next::Stay(self.read())
            }
            (Purpose::Read, Ok(Answer::Record(record))) => {
                // Current as of this answer, unless a change was announced after it was asked.
                self.stale = std::mem::take(&mut self.changed_while_reading);
                self.loaded = Some(record);
                self.errors.clear();
                Next::Stay(self.refresh_if_stale())
            }
            (Purpose::Save, Ok(Answer::Record(record))) => self.saved(record),
            (Purpose::Save, Err(Failure::Refused(error))) => {
                self.refused(&error);
                Next::Stay(None)
            }
            (Purpose::Delete, Ok(Answer::Done)) => self.leave(text::DELETED, NoticeLevel::Info),
            (purpose, outcome) => {
                // A read that did not come leaves `stale` as it was (set by any change
                // announced meanwhile), so the old record is never taken as current.
                if purpose == Purpose::Read {
                    self.changed_while_reading = false;
                }
                self.status.unexpected(&outcome);
                Next::Stay(None)
            }
        }
    }

    /// A record changed on the server: an unedited form loads it again, an edited one keeps
    /// its edits and says so, a deleted one's form goes back.
    pub(super) fn changed(&mut self, change: &Change) -> Next {
        let about_this = change.record_type == self.record_type
            && match &self.target {
                Target::Existing(name) => *name == change.name,
                Target::Single => true,
                Target::New => false,
            };
        if !about_this {
            return Next::Stay(None);
        }
        match change.kind {
            ChangeKind::Created => Next::Stay(None),
            ChangeKind::Deleted => self.leave(text::DELETED_ON_SERVER, NoticeLevel::Error),
            ChangeKind::Updated => {
                self.stale = true;
                let reading =
                    self.status.waiting.is_some_and(|waiting| waiting.purpose == Purpose::Read);
                if reading {
                    self.changed_while_reading = true;
                }
                if !self.drafts.is_empty() {
                    // A single record is written whole: saving now would undo the other change.
                    let notice = if self.target == Target::Single {
                        text::SINGLE_CHANGED_ON_SERVER
                    } else {
                        text::CHANGED_ON_SERVER
                    };
                    self.status.error(notice);
                }
                Next::Stay(self.refresh_if_stale())
            }
        }
    }

    /// The title: `New Company`, `Company: Acme`, or a single record type's label.
    fn title(&self) -> String {
        let label = self.description.as_ref().map_or(&self.label, |d| &d.form_view.label);
        match &self.target {
            Target::New => format!("{} {label}", text::NEW_PREFIX),
            Target::Existing(name) => format!("{label}: {name}"),
            Target::Single => label.clone(),
        }
    }

    /// The visible fields, by section; a section with none left is not shown.
    fn sections(&self, description: &RecordTypeDescription) -> Vec<SectionState> {
        let may_change = self.may_change(description);
        description
            .form_view
            .sections
            .iter()
            .filter_map(|section| {
                let fields: Vec<FieldState> = section
                    .fields
                    .iter()
                    .filter(|field| is_visible(description, field))
                    .map(|field| {
                        self.field_state(field, is_read_only(description, field, may_change))
                    })
                    .collect();
                (!fields.is_empty()).then(|| SectionState { label: section.label.clone(), fields })
            })
            .collect()
    }

    fn field_state(&self, field: &FormField, read_only: bool) -> FieldState {
        FieldState {
            name: field.name.clone(),
            label: field.label.clone(),
            kind: field.kind.clone(),
            value: self.value(&field.name),
            required: field.required,
            read_only,
            secret: false,
            error: self
                .draft_issue(field)
                .map(text::issue_text)
                .or_else(|| self.errors.get(&field.name).cloned()),
        }
    }

    /// Whether Save can be used: some valid draft changes something, no draft fails its field's
    /// type, every required field is filled, and a single record is not out of date (it is
    /// written whole, so saving would undo the other change).
    fn may_save(&self, description: &RecordTypeDescription) -> bool {
        let may_change = self.may_change(description);
        !self.changes(description).is_empty()
            && !visible_fields(description).any(|field| self.draft_issue(field).is_some())
            && required_filled(description, may_change, |field| self.saved_value(field))
            && !(self.target == Target::Single && self.stale)
    }

    /// Why field `field`'s draft does not fit its type, if it has a draft that does not.
    fn draft_issue(&self, field: &FormField) -> Option<Issue> {
        self.drafts.get(&field.name).and_then(|draft| check(&field.kind, draft).err())
    }

    /// The valid drafts that change something, as they are saved (an empty string as `null`).
    fn changes(&self, description: &RecordTypeDescription) -> RecordBody {
        visible_fields(description)
            .filter_map(|field| {
                let saved = check(&field.kind, self.drafts.get(&field.name)?).ok()?;
                (saved != self.loaded_value(&field.name)).then(|| (field.name.clone(), saved))
            })
            .collect()
    }

    /// Field `field`'s value as it would be saved: its valid draft, else the loaded value.
    fn saved_value(&self, field: &FormField) -> Value {
        self.drafts
            .get(&field.name)
            .and_then(|draft| check(&field.kind, draft).ok())
            .unwrap_or_else(|| self.loaded_value(&field.name))
    }

    /// Whether the record may be changed now: it is loaded, and the user has the create right
    /// (a new record) or the write right (a stored one).
    fn may_change(&self, description: &RecordTypeDescription) -> bool {
        let rights = effective(description.rights, description.owner_only);
        let right = if self.target == Target::New { rights.create } else { rights.write };
        self.loaded.is_some() && right
    }

    /// Field `name`'s value as shown: the draft as sent, else the loaded value, else `null`.
    fn value(&self, name: &str) -> Value {
        self.drafts.get(name).cloned().unwrap_or_else(|| self.loaded_value(name))
    }

    fn loaded_value(&self, name: &str) -> Value {
        self.loaded.as_ref().and_then(|record| record.get(name)).cloned().unwrap_or(Value::Null)
    }

    /// The description again if it is missing, else the record.
    fn reload_ask(&mut self) -> Option<Ask> {
        if self.description.is_none() {
            let describe = Request::Describe { record_type: self.record_type.clone() };
            return Some(Ask::new(Purpose::Describe, describe));
        }
        self.read()
    }

    /// The record read again, unless it is new; the form is then up to date as of the answer.
    fn read(&mut self) -> Option<Ask> {
        let path = self.description.as_ref()?.path.clone();
        let request = match &self.target {
            Target::New => return None,
            Target::Existing(name) => Request::Read { path, name: name.clone() },
            Target::Single => Request::ReadSingle { path },
        };
        // `stale` is cleared only when the answer comes: a read that fails leaves it.
        self.changed_while_reading = false;
        Some(Ask::new(Purpose::Read, request))
    }

    /// The record read again if it changed on the server, nothing is out and nothing is drafted.
    fn refresh_if_stale(&mut self) -> Option<Ask> {
        if self.stale && !self.status.busy() && self.drafts.is_empty() { self.read() } else { None }
    }

    /// A new record: every field the user can fill. A stored one: only the changed fields. A
    /// single record type's record is replaced whole: the loaded record with the edits.
    fn save_ask(&self) -> Option<Ask> {
        let description = self.description.as_deref()?;
        let path = description.path.clone();
        let request = match &self.target {
            Target::New => {
                let may_change = self.may_change(description);
                let body = visible_fields(description)
                    .filter(|field| !is_read_only(description, field, may_change))
                    .map(|field| (field.name.clone(), self.saved_value(field)))
                    .collect();
                Request::Create { path, body }
            }
            Target::Existing(name) => {
                Request::Update { path, name: name.clone(), changes: self.changes(description) }
            }
            Target::Single => {
                let mut body = self.loaded.clone().unwrap_or_default();
                body.extend(self.changes(description));
                Request::ReplaceSingle { path, body }
            }
        };
        Some(Ask::new(Purpose::Save, request))
    }

    fn delete_ask(&self) -> Option<Ask> {
        let (Some(description), Target::Existing(name)) = (&self.description, &self.target) else {
            return None;
        };
        let request = Request::Delete { path: description.path.clone(), name: name.clone() };
        Some(Ask::new(Purpose::Delete, request))
    }

    /// The save went through: the form shows the record as stored, under the name it came back
    /// with (a new record's, or a stored one renamed by a change to its naming field). A change
    /// the feed announced before the answer came may not be in it, so the record is then read
    /// again.
    fn saved(&mut self, record: RecordBody) -> Next {
        if let Some(name) = record.get(NAME_KEY).and_then(Value::as_str)
            && self.target != Target::Single
        {
            self.target = Target::Existing(name.to_owned());
        }
        self.loaded = Some(record);
        self.drafts.clear();
        self.errors.clear();
        self.touched = true;
        self.status.info(text::SAVED);
        Next::Stay(self.refresh_if_stale())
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

    /// Goes back to the screen before, which shows `message`; a stored record's row goes from the
    /// list behind.
    fn leave(&mut self, message: &str, level: NoticeLevel) -> Next {
        self.touched = true;
        let removed = match &self.target {
            Target::Existing(name) => Some(name.clone()),
            Target::New | Target::Single => None,
        };
        Next::Leave(Arrival { notice: Some(Notice { level, text: message.to_owned() }), removed })
    }
}
