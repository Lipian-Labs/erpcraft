// SPDX-License-Identifier: AGPL-3.0-only
//! A form's drafts: what they would save, whether Save can be used, and how they sit on a record
//! loaded under them.

use erpcraft_api::{FormField, RecordTypeDescription};
use serde_json::Value;

use crate::RecordBody;

use super::super::form_layout::{find_field, required_filled, visible_fields};
use super::super::value_check::{Issue, check};
use super::{FormScreen, Target};

impl FormScreen {
    /// Whether Save can be used: some valid draft changes something, no draft fails its field's
    /// type, and every required field is filled. A single record out of date is held back only
    /// when the form has no version to state: it is written whole, so an unchecked save would
    /// undo the other change. With a version, the server refuses a save made on the old one
    /// and the form loads the new one under the drafts.
    pub(super) fn may_save(&self, description: &RecordTypeDescription) -> bool {
        let may_change = self.may_change(description);
        let unchecked_overwrite =
            self.target == Target::Single && self.stale && self.version.is_none();
        !self.changes(description).is_empty()
            && !visible_fields(description).any(|field| self.draft_issue(field).is_some())
            && required_filled(description, may_change, |field| self.saved_value(field))
            && !unchecked_overwrite
    }

    /// Why field `field`'s draft does not fit its type, if it has a draft that does not.
    pub(super) fn draft_issue(&self, field: &FormField) -> Option<Issue> {
        self.drafts.get(&field.name).and_then(|draft| check(&field.kind, draft).err())
    }

    /// The valid drafts that change something, as they are saved (an empty string as `null`).
    pub(super) fn changes(&self, description: &RecordTypeDescription) -> RecordBody {
        visible_fields(description)
            .filter_map(|field| {
                let saved = check(&field.kind, self.drafts.get(&field.name)?).ok()?;
                (saved != self.loaded_value(&field.name)).then(|| (field.name.clone(), saved))
            })
            .collect()
    }

    /// Field `field`'s value as it would be saved: its valid draft, else the loaded value.
    pub(super) fn saved_value(&self, field: &FormField) -> Value {
        self.drafts
            .get(&field.name)
            .and_then(|draft| check(&field.kind, draft).ok())
            .unwrap_or_else(|| self.loaded_value(&field.name))
    }

    /// Puts the drafts on top of `record`, about to be loaded: a draft the record now agrees
    /// with (as sent, or as it would be saved) goes, every other stays as it was sent.
    pub(super) fn rebase(&mut self, record: &RecordBody) {
        let description = self.description.clone();
        self.drafts.retain(|name, draft| {
            let stored = record.get(name).unwrap_or(&Value::Null);
            if *draft == *stored {
                return false;
            }
            let field = description.as_deref().and_then(|d| find_field(d, name));
            let saved = field.and_then(|field| check(&field.kind, &*draft).ok());
            saved.as_ref() != Some(stored)
        });
    }
}
