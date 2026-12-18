// SPDX-License-Identifier: AGPL-3.0-only
//! One record's form: its description's form view filled with the record (or empty for a new
//! one), the user's drafts kept apart from the values loaded. A draft is exactly what was last
//! sent to a field, valid or not; a save sends only the valid drafts that change something, is
//! held back while any draft fails its field's type, and Discard brings the loaded values back.
//!
//! A stored record is addressed by its id once read, and every write states the version it was
//! read at, so a write made on an old version is refused and the form loads the new one under
//! the drafts (`write`). The drafts live in `drafts`, changes announced by the feed in `feed`,
//! and the link ids a save sends back in `links`.

mod drafts;
mod feed;
mod links;
mod write;

pub(super) use write::leaves_unknown;

use std::collections::BTreeMap;
use std::sync::Arc;

use erpcraft_api::{FormField, RecordTypeDescription, RecordTypeSummary};
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, CommandError, Failure, FieldState, RecordBody, RecordTarget,
    RecordVersion, Request, RequestId, Route, SectionState, Snapshot,
};

use super::form_layout::{blank_record, find_field, is_read_only, is_visible};
use super::list::NAME_KEY;
use super::offer::{effective, offer};
use super::screen::Next;
use super::status::{Ask, Purpose, Status};
use super::text;

/// The key of a stored record's numeric id in its body.
const ID_KEY: &str = "id";

/// Which record a form holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// A record not yet created.
    New,
    /// A stored record, by name (as shown; requests use the id once known).
    Existing(String),
    /// A single record type's one record, which has no name.
    Single,
}

/// A save or delete that is out, kept until its answer comes so that one whose outcome is not
/// known can be sent again exactly.
#[derive(Debug, Clone)]
struct SentWrite {
    purpose: Purpose,
    request: Request,
    /// The first attempt, when this one is a retry.
    first: Option<RequestId>,
}

/// A save or delete whose answer was lost: it may or may not have been applied.
#[derive(Debug, Clone)]
struct UnknownWrite {
    purpose: Purpose,
    request: Request,
    /// The first attempt, which every retry repeats.
    first: RequestId,
    /// Whether it may still be sent again: false once the runner answered a retry with
    /// [`Failure::CannotRetry`].
    retryable: bool,
    /// The user pressed Reload to give it up: a read that succeeds ends the state, one that
    /// fails keeps it.
    giving_up: bool,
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
    /// The loaded record's numeric id, once known: later requests address it by id.
    id: Option<i64>,
    /// The loaded record's version: every write states it.
    version: Option<RecordVersion>,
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
    /// A write was refused because the record changed since it was read, and the read of the
    /// new version has not succeeded yet: Save and Delete wait for it, Reload is enabled over
    /// the drafts.
    read_owed: bool,
    /// The save or delete out, if one is.
    sent: Option<SentWrite>,
    /// The save or delete whose outcome is not known, if any: the fields are read-only and
    /// Retry sends it again.
    unknown: Option<UnknownWrite>,
    /// Changes to other records of this type seen while a save was out or its outcome not
    /// known, kept until the save resolves: one of them may be about the record the save names
    /// (a new record's, a renamed one's).
    seen: feed::SeenChanges,
    /// A save or delete went through, or may have: the list behind must load again.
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
            id: None,
            version: None,
            drafts: RecordBody::new(),
            errors: BTreeMap::new(),
            stale: false,
            changed_while_reading: false,
            read_owed: false,
            sent: None,
            unknown: None,
            seen: feed::SeenChanges::default(),
            touched: false,
            status: Status::default(),
        }
    }

    /// A single record type's form, before its description has come.
    pub(super) fn single(summary: &RecordTypeSummary) -> Self {
        Self::with(&summary.name, &summary.label, Target::Single)
    }

    /// A stored record's form, before the record has been read (by name: its id comes with it).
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

    /// Whether a save or delete went through on this form, or may have.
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

    /// The stored record's id, once known.
    pub(super) fn record_id(&self) -> Option<i64> {
        self.id
    }

    /// Whether the save or delete the form is busy with repeats one whose outcome is not known
    /// (a retry): an answer that settles nothing leaves that outcome not known.
    pub(super) fn write_unresolved(&self) -> bool {
        self.unknown.is_some()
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
        let sections = self.description.as_deref().map(|d| self.sections(d)).unwrap_or_default();
        Snapshot {
            route: Route::Form {
                record_type: self.record_type.clone(),
                name: self.record_name().map(str::to_owned),
            },
            title: self.title(),
            busy: self.status.busy(),
            notice: self.status.notice.clone(),
            sections,
            table: None,
            actions: self.actions(),
        }
    }

    /// Back, Reload, Save, Discard, Retry (only while a write's outcome is not known and it may
    /// be sent again), Delete (only on a stored record, with the delete right), Sign out. While
    /// a write's outcome is not known or a fresh read is owed, Save and Delete wait and Reload
    /// is enabled over the drafts (never on a new record, which has nothing to read).
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        let drafted = !self.drafts.is_empty();
        let unknown = self.unknown.is_some();
        let held = unknown || self.read_owed;
        let description = self.description.as_deref();
        let readable = description.is_none() || self.target != Target::New;
        let may_save = !held && description.is_some_and(|d| self.may_save(d));
        let mut actions = vec![
            offer(Action::Back, true, busy),
            offer(Action::Reload, readable && (held || !drafted), busy),
            offer(Action::Save, may_save, busy),
            offer(Action::Discard, drafted || unknown, busy),
        ];
        if self.unknown.as_ref().is_some_and(|unknown| unknown.retryable) {
            actions.push(offer(Action::Retry, true, busy));
        }
        let may_delete = description.is_some_and(|d| effective(d.rights, d.owner_only).delete);
        if may_delete && matches!(self.target, Target::Existing(_)) {
            actions.push(offer(Action::Delete, self.loaded.is_some() && !held, busy));
        }
        actions.push(offer(Action::SignOut, true, busy));
        actions
    }

    /// Keeps `value` as field `name`'s draft, exactly as sent, if the field is shown and the user
    /// may change it (the shell has already refused a value over the cap); whether its type
    /// takes it shows as the field's error. Back at the loaded value, the draft goes, and if
    /// that was the last one and the record changed on the server, it is read again.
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

    /// Reload, Save, Discard, Delete, Retry. Reload and Discard also give up on a write whose
    /// outcome is not known: Reload reads the record with the drafts kept on top, and ends the
    /// state only once that read succeeds; Discard ends it at once, drops the drafts and reads
    /// a stored record (a new record's form is just emptied).
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let ask = match action {
            Action::Reload => {
                let ask = self.reload_ask();
                if ask.is_some()
                    && let Some(unknown) = &mut self.unknown
                {
                    unknown.giving_up = true;
                }
                ask
            }
            Action::Save => self.save_ask(),
            Action::Discard => {
                if self.unknown.is_some() {
                    self.give_up_write();
                }
                self.drafts.clear();
                self.errors.clear();
                self.status.notice = None;
                // The loaded values are out of date if the record changed meanwhile.
                return Ok(Next::Stay(self.refresh_if_stale()));
            }
            Action::Delete => self.delete_ask(),
            Action::Retry => self.retry_ask(),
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
            (Purpose::Read, Ok(Answer::Record { record, version })) => {
                self.read_answered(record, version)
            }
            (Purpose::Save | Purpose::Delete, outcome) => self.write_answered(purpose, outcome),
            (purpose, outcome) => {
                // A read that did not come leaves `stale` as it was (set by any change
                // announced meanwhile), so the old record is never taken as current; a write
                // whose outcome is not known stays so, and a read owed is still owed.
                if purpose == Purpose::Read {
                    self.changed_while_reading = false;
                    if let Some(unknown) = &mut self.unknown {
                        unknown.giving_up = false;
                    }
                }
                self.status.unexpected(&outcome);
                Next::Stay(None)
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
            sensitive: false,
            scannable: false,
            error: self
                .draft_issue(field)
                .map(text::issue_text)
                .or_else(|| self.errors.get(&field.name).cloned()),
        }
    }

    /// Whether the record may be changed now: it is loaded, no write's outcome is unknown, and
    /// the user has the create right (a new record) or the write right (a stored one).
    fn may_change(&self, description: &RecordTypeDescription) -> bool {
        let rights = effective(description.rights, description.owner_only);
        let right = if self.target == Target::New { rights.create } else { rights.write };
        self.loaded.is_some() && self.unknown.is_none() && right
    }

    /// Field `name`'s value as shown: the draft as sent, else the loaded value, else `null`.
    fn value(&self, name: &str) -> Value {
        self.drafts.get(name).cloned().unwrap_or_else(|| self.loaded_value(name))
    }

    fn loaded_value(&self, name: &str) -> Value {
        self.loaded.as_ref().and_then(|record| record.get(name)).cloned().unwrap_or(Value::Null)
    }

    /// How requests name the stored record: by id once known, by name before.
    fn record_target(&self) -> Option<RecordTarget> {
        let Target::Existing(name) = &self.target else { return None };
        Some(self.id.map_or_else(|| RecordTarget::Name(name.clone()), RecordTarget::Id))
    }

    /// A read came back. With drafts on top (a read after a stale write, or one giving up a
    /// write whose outcome is not known), an answer a change announced meanwhile may be older
    /// than is not measured against them: the record is read again and the drafts kept whole.
    /// Otherwise the record is taken, current unless a change was announced after it was
    /// asked; a read owed is paid, and a write being given up is given up.
    fn read_answered(&mut self, record: RecordBody, version: Option<RecordVersion>) -> Next {
        let changed = std::mem::take(&mut self.changed_while_reading);
        if changed && !self.drafts.is_empty() {
            self.stale = true;
            return Next::Stay(self.read());
        }
        if self.unknown.as_ref().is_some_and(|unknown| unknown.giving_up) {
            self.give_up_write();
        }
        // After the give-up: this answer is the read it asked for.
        self.stale = changed;
        self.read_owed = false;
        self.take_record(record, version);
        self.errors.clear();
        Next::Stay(self.refresh_if_stale())
    }

    /// Ends the not-known state of a write the user gave up: the changes seen for it are
    /// forgotten, a stored record is out of date (the write may have landed), and a new
    /// record's form forgets a reset kept for a create that is no longer followed.
    fn give_up_write(&mut self) {
        self.unknown = None;
        self.seen = feed::SeenChanges::default();
        self.stale = self.target != Target::New;
    }

    /// Takes a record as the server sent it: its body, id, version and name (a new record's
    /// once created, or a stored one's renamed by a change to its naming field, here or
    /// elsewhere). Drafts it now agrees with go (`drafts::rebase`), the others stay on top.
    fn take_record(&mut self, record: RecordBody, version: Option<RecordVersion>) {
        if let Some(id) = record.get(ID_KEY).and_then(Value::as_i64) {
            self.id = Some(id);
        }
        if let Some(name) = record.get(NAME_KEY).and_then(Value::as_str)
            && self.target != Target::Single
        {
            self.target = Target::Existing(name.to_owned());
        }
        self.version = version;
        self.rebase(&record);
        self.loaded = Some(record);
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
            Target::Existing(_) => Request::Read { path, record: self.record_target()? },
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
}
