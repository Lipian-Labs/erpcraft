// SPDX-License-Identifier: AGPL-3.0-only
//! What a form does with the change feed: a change to its record (matched by id when the form
//! knows it, by name otherwise), changes seen while a save is out, and the feed's reset.

use std::collections::VecDeque;

use crate::{ChangeKind, NoticeLevel, Request};

use super::super::screen::{Change, Next};
use super::super::status::{Ask, Purpose};
use super::super::text;
use super::{FormScreen, Target};

/// How many changes to other records a form remembers while one save is out. A save takes one
/// round trip; more changes of its record type than this in that time are not expected, and the
/// oldest are dropped first.
const MAX_SEEN_CHANGES: usize = 16;

/// Changes to records of the form's type that did not match its record while a save was out.
#[derive(Debug, Default)]
pub(super) struct SeenChanges {
    /// The changes kept, oldest first: the record's id, if the feed gave it, and its name.
    changes: VecDeque<(Option<i64>, String)>,
    /// Some were dropped to stay within the bound: one of them may have been about the record.
    overflowed: bool,
}

impl SeenChanges {
    /// Remembers a change to the record `id` or `name`, dropping the oldest when full.
    fn remember(&mut self, id: Option<i64>, name: &str) {
        if self.changes.len() >= MAX_SEEN_CHANGES {
            self.changes.pop_front();
            self.overflowed = true;
        }
        self.changes.push_back((id, name.to_owned()));
    }

    /// Whether one of the changes may have been about the record the save's answer names: by id
    /// when both sides have one, by name otherwise; and always once any change was dropped.
    pub(super) fn any_about(&self, id: Option<i64>, name: Option<&str>) -> bool {
        self.overflowed
            || self.changes.iter().any(|(seen_id, seen_name)| match (seen_id, id) {
                (Some(seen_id), Some(id)) => *seen_id == id,
                _ => name.is_some_and(|name| name == seen_name),
            })
    }
}

impl FormScreen {
    /// A record changed on the server: an unedited form loads it again, an edited one keeps
    /// its edits and says so, a deleted one's form goes back. A change to another record of the
    /// type while a save is out is remembered: the save's answer may show it was this one.
    pub(in super::super) fn changed(&mut self, change: &Change) -> Next {
        if change.record_type != self.record_type {
            return Next::Stay(None);
        }
        if !self.is_about(change) {
            // Out, or not known: the save is unresolved either way.
            let sending = self.sent.as_ref().is_some_and(|sent| sent.purpose == Purpose::Save);
            let unresolved =
                self.unknown.as_ref().is_some_and(|unknown| unknown.purpose == Purpose::Save);
            if (sending || unresolved) && change.kind != ChangeKind::Created {
                self.seen.remember(change.id, &change.name);
            }
            return Next::Stay(None);
        }
        match change.kind {
            ChangeKind::Created => Next::Stay(None),
            ChangeKind::Deleted => self.leave(text::DELETED_ON_SERVER, NoticeLevel::Error),
            ChangeKind::Updated => self.out_of_date(),
        }
    }

    /// The change feed lost track: the record may have changed, so the form counts itself out
    /// of date. A new record has nothing stored to be out of date, unless its create is out or
    /// its outcome not known: the reset is then kept, and the create's answer followed by a read.
    pub(in super::super) fn reset(&mut self) -> Next {
        if self.target == Target::New {
            self.stale = self.sent.is_some() || self.unknown.is_some();
            return Next::Stay(None);
        }
        self.out_of_date()
    }

    /// Marks the record out of date while the form is in the history, to be read when Back
    /// returns to it.
    pub(in super::super) fn mark_stale(&mut self) {
        if self.target != Target::New {
            self.stale = true;
        }
    }

    /// The form is open again after Back: it reads its record if it went out of date.
    pub(in super::super) fn arrive(&mut self) -> Option<Ask> {
        self.refresh_if_stale()
    }

    /// Loads again what a refusal kept from loading: the description if it has not come, else
    /// the stored record, by the stale rules (not over drafts, which stay for Save; a write
    /// whose outcome is not known stays so: nothing is given up for the person).
    pub(in super::super) fn load_again(&mut self) -> Option<Ask> {
        if self.description.is_none() {
            let describe = Request::Describe { record_type: self.record_type.clone() };
            return Some(Ask::new(Purpose::Describe, describe));
        }
        self.mark_stale();
        self.refresh_if_stale()
    }

    /// Whether `change`, of this record type, is about the form's record.
    fn is_about(&self, change: &Change) -> bool {
        match (&self.target, self.id, change.id) {
            (Target::Existing(_), Some(id), Some(changed)) => id == changed,
            (Target::Existing(name), _, _) => *name == change.name,
            (Target::Single, _, _) => true,
            (Target::New, _, _) => false,
        }
    }

    /// The record changed on the server: it is read again once nothing is out and nothing is
    /// drafted; an edited form keeps its edits and says what saving will do.
    fn out_of_date(&mut self) -> Next {
        self.stale = true;
        let reading = self.status.waiting.is_some_and(|waiting| waiting.purpose == Purpose::Read);
        if reading {
            self.changed_while_reading = true;
        }
        if !self.drafts.is_empty() && self.unknown.is_none() {
            let notice = if self.version.is_some() {
                text::CHANGED_ON_SERVER_CHECKED
            } else if self.target == Target::Single {
                text::SINGLE_CHANGED_ON_SERVER
            } else {
                text::CHANGED_ON_SERVER
            };
            self.status.error(notice);
        }
        Next::Stay(self.refresh_if_stale())
    }
}
