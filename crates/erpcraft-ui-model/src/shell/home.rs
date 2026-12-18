// SPDX-License-Identifier: AGPL-3.0-only
//! The home screen: the record types the user may read, one row each, opened by name.

use erpcraft_api::{FieldKind, RecordTypeKind, RecordTypeSummary};
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, ColumnState, CommandError, Failure, Request, Route, RowState,
    Snapshot, TableState,
};

use super::form::FormScreen;
use super::list::ListScreen;
use super::offer::{effective, offer};
use super::screen::{Next, Screen};
use super::status::{Ask, Purpose, RowsLoad, Status};
use super::text;

/// The home screen's state.
#[derive(Debug, Default)]
pub(super) struct HomeScreen {
    /// The record types shown: readable, of a kind this client opens, in the server's order.
    record_types: Vec<RecordTypeSummary>,
    /// How far the record types have loaded: they are asked for as the screen opens.
    load: RowsLoad,
    pub(super) status: Status,
}

impl HomeScreen {
    /// What the screen shows.
    pub(super) fn snapshot(&self) -> Snapshot {
        let columns =
            vec![column("label", text::RECORD_TYPE_COLUMN), column("name", text::NAME_COLUMN)];
        let rows: Vec<RowState> = self
            .record_types
            .iter()
            .map(|summary| RowState {
                key: summary.name.clone(),
                cells: vec![
                    Value::String(summary.label.clone()),
                    Value::String(summary.name.clone()),
                ],
            })
            .collect();
        let content = self.load.content(&rows);
        Snapshot {
            route: Route::Home,
            title: text::HOME_TITLE.to_owned(),
            busy: self.status.busy(),
            notice: self.status.notice.clone(),
            sections: Vec::new(),
            table: Some(TableState { columns, rows, has_more: false, content }),
            actions: self.actions(),
        }
    }

    /// Reload, Two-factor sign-in (the shell opens that screen) and Sign out.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        vec![
            offer(Action::Reload, true, busy),
            offer(Action::TwoFactor, true, busy),
            offer(Action::SignOut, true, busy),
        ]
    }

    /// Asks for the record types again.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        if action != Action::Reload {
            return Err(CommandError::NotAvailable(action));
        }
        self.status.notice = None;
        Ok(Next::Stay(Some(self.load_again())))
    }

    /// Asks for the record types again: on Reload, and on coming back from the two-factor
    /// screen the shell opened in place of a read refused for a factor not set up.
    pub(super) fn load_again(&mut self) -> Ask {
        self.load = RowsLoad::Pending;
        Ask::new(Purpose::RecordTypes, Request::RecordTypes)
    }

    /// Opens a record type: its list, or its one record's form for a single record type. Its
    /// description is asked for first.
    pub(super) fn open_row(&self, key: &str) -> Result<Next, CommandError> {
        let summary = self
            .record_types
            .iter()
            .find(|summary| summary.name == key)
            .ok_or_else(|| CommandError::NoSuchRow(key.to_owned()))?;
        let screen = match summary.kind {
            RecordTypeKind::Single => Screen::Form(Box::new(FormScreen::single(summary))),
            RecordTypeKind::Standalone | RecordTypeKind::Unknown => {
                Screen::List(ListScreen::opening(summary))
            }
        };
        let describe = Request::Describe { record_type: summary.name.clone() };
        Ok(Next::Open(screen, Some(Ask::new(Purpose::Describe, describe))))
    }

    /// Takes the record types.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match (purpose, outcome) {
            (Purpose::RecordTypes, Ok(Answer::RecordTypes(record_types))) => {
                self.record_types = record_types.into_iter().filter(is_shown).collect();
                self.load = RowsLoad::Done;
            }
            (_, outcome) => {
                self.load = RowsLoad::Failed;
                self.status.unexpected(&outcome);
            }
        }
        Next::Stay(None)
    }
}

/// Whether a record type is on the home screen: the user may read it, and it is a kind this
/// client knows how to open.
fn is_shown(summary: &RecordTypeSummary) -> bool {
    let known = matches!(summary.kind, RecordTypeKind::Standalone | RecordTypeKind::Single);
    known && effective(summary.rights, summary.owner_only).read
}

/// A text column of the home table.
fn column(field: &str, label: &str) -> ColumnState {
    ColumnState { field: field.to_owned(), label: label.to_owned(), kind: FieldKind::Text }
}
