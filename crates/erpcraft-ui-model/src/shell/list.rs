// SPDX-License-Identifier: AGPL-3.0-only
//! A record type's list: its description's list view, filled page by page, rows keyed by
//! record name.

use std::sync::Arc;

use erpcraft_api::{RecordTypeDescription, RecordTypeSummary};
use serde_json::Value;

use crate::{
    Action, ActionState, Answer, ColumnState, CommandError, Failure, RecordBody, RecordTarget,
    Request, Route, RowState, Snapshot, TableState,
};

use super::form::FormScreen;
use super::offer::{effective, offer};
use super::screen::{Change, Next, Screen};
use super::status::{Ask, Purpose, RowsLoad, Status};

/// The key of a record's name in its body.
pub(super) const NAME_KEY: &str = "name";

/// A list's state.
#[derive(Debug)]
pub(super) struct ListScreen {
    record_type: String,
    /// The record type's label, from the home screen, until the description comes.
    label: String,
    description: Option<Arc<RecordTypeDescription>>,
    rows: Vec<RowState>,
    /// Where the next page starts; `None` when the last page is loaded.
    cursor: Option<String>,
    /// Records changed since the rows were asked for: the first page must be loaded again.
    stale: bool,
    /// How far the rows have loaded, so the list is not called empty before its first page.
    load: RowsLoad,
    pub(super) status: Status,
}

impl ListScreen {
    /// The list of `summary`'s record type, before its description has come.
    pub(super) fn opening(summary: &RecordTypeSummary) -> Self {
        Self {
            record_type: summary.name.clone(),
            label: summary.label.clone(),
            description: None,
            rows: Vec::new(),
            cursor: None,
            stale: false,
            load: RowsLoad::Pending,
            status: Status::default(),
        }
    }

    /// The record type's name.
    pub(super) fn record_type(&self) -> &str {
        &self.record_type
    }

    /// What the list shows. It has no table until its description has come.
    pub(super) fn snapshot(&self) -> Snapshot {
        let list_view =
            self.description.as_ref().and_then(|description| description.list_view.as_ref());
        let title = list_view.map_or_else(|| self.label.clone(), |view| view.label.clone());
        let table = self.description.as_ref().map(|_| TableState {
            columns: list_view
                .map(|view| {
                    view.columns
                        .iter()
                        .map(|column| ColumnState {
                            field: column.field.clone(),
                            label: column.label.clone(),
                            kind: column.kind.clone(),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            rows: self.rows.clone(),
            has_more: self.cursor.is_some(),
            content: self.load.content(&self.rows),
        });
        Snapshot {
            route: Route::List { record_type: self.record_type.clone() },
            title,
            busy: self.status.busy(),
            notice: self.status.notice.clone(),
            sections: Vec::new(),
            table,
            actions: self.actions(),
        }
    }

    /// Back, Reload, New (only with the create right), Load more, Sign out.
    pub(super) fn actions(&self) -> Vec<ActionState> {
        let busy = self.status.busy();
        let may_create = self.description.as_ref().is_some_and(|description| {
            effective(description.rights, description.owner_only).create
        });
        let mut actions = vec![offer(Action::Back, true, busy), offer(Action::Reload, true, busy)];
        if may_create {
            actions.push(offer(Action::New, true, busy));
        }
        actions.push(offer(Action::LoadMore, self.cursor.is_some(), busy));
        actions.push(offer(Action::SignOut, true, busy));
        actions
    }

    /// Reload, Load more, New. Load more on rows known to be out of date loads the first page
    /// instead, so a page is never added to rows that are not current.
    pub(super) fn invoke(&mut self, action: Action) -> Result<Next, CommandError> {
        let next = match (action, self.description.clone()) {
            (Action::Reload, None) => Next::Stay(Some(self.describe())),
            (Action::Reload, Some(_)) => Next::Stay(self.first_page()),
            (Action::LoadMore, Some(_)) if self.stale && self.cursor.is_some() => {
                Next::Stay(self.first_page())
            }
            (Action::LoadMore, Some(description)) => {
                let cursor = self.cursor.clone().ok_or(CommandError::NotAvailable(action))?;
                let request =
                    Request::List { path: description.path.clone(), cursor: Some(cursor) };
                Next::Stay(Some(Ask::new(Purpose::NextPage, request)))
            }
            (Action::New, Some(description)) => {
                Next::Open(Screen::Form(Box::new(FormScreen::new_record(description))), None)
            }
            _ => return Err(CommandError::NotAvailable(action)),
        };
        self.status.notice = None;
        Ok(next)
    }

    /// Opens a record's form; its record is read first, by name (its id comes with it).
    pub(super) fn open_row(&self, key: &str) -> Result<Next, CommandError> {
        let description = self
            .description
            .as_ref()
            .filter(|_| self.rows.iter().any(|row| row.key == key))
            .ok_or_else(|| CommandError::NoSuchRow(key.to_owned()))?;
        let form = FormScreen::existing(Arc::clone(description), key);
        let record = RecordTarget::Name(key.to_owned());
        let read = Request::Read { path: description.path.clone(), record };
        Ok(Next::Open(Screen::Form(Box::new(form)), Some(Ask::new(Purpose::Read, read))))
    }

    /// Takes the description or a page; loads the first page again if records changed
    /// meanwhile.
    pub(super) fn answer(&mut self, purpose: Purpose, outcome: Result<Answer, Failure>) -> Next {
        match (purpose, outcome) {
            (Purpose::Describe, Ok(Answer::Described(description))) => {
                self.description = Some(Arc::from(description));
                return Next::Stay(self.first_page());
            }
            (Purpose::FirstPage, Ok(Answer::Page { records, cursor })) => {
                self.rows = rows(self.description.as_deref(), &records);
                self.cursor = cursor;
                self.load = RowsLoad::Done;
            }
            (Purpose::NextPage, Ok(Answer::Page { records, cursor })) => {
                self.rows.extend(rows(self.description.as_deref(), &records));
                self.cursor = cursor;
            }
            (purpose, outcome) => {
                // A first page that did not come leaves the rows as out of date as before, and
                // the list is not empty but failed. A next page that did not come leaves the
                // rows loaded so far as they were.
                if purpose == Purpose::FirstPage {
                    self.stale = true;
                    self.load = RowsLoad::Failed;
                }
                self.status.unexpected(&outcome);
                return Next::Stay(None);
            }
        }
        Next::Stay(self.refresh_if_stale())
    }

    /// A record of this type changed: the first page is loaded again, by one request however
    /// many changes come while one is out.
    pub(super) fn changed(&mut self, change: &Change) -> Next {
        if change.record_type != self.record_type {
            return Next::Stay(None);
        }
        self.stale = true;
        Next::Stay(self.refresh_if_stale())
    }

    /// Marks the rows as out of date, for when the list is not on screen.
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Loads again what a refusal kept from loading: the description if it has not come, else
    /// the first page.
    pub(super) fn load_again(&mut self) -> Option<Ask> {
        if self.description.is_none() {
            return Some(self.describe());
        }
        self.stale = true;
        self.refresh_if_stale()
    }

    /// Drops a deleted record's row.
    pub(super) fn remove_row(&mut self, name: &str) {
        self.rows.retain(|row| row.key != name);
    }

    /// The first page again if the rows are out of date and nothing is out.
    pub(super) fn refresh_if_stale(&mut self) -> Option<Ask> {
        if self.stale && !self.status.busy() { self.first_page() } else { None }
    }

    /// Asks for the description.
    fn describe(&self) -> Ask {
        Ask::new(Purpose::Describe, Request::Describe { record_type: self.record_type.clone() })
    }

    /// Asks for the first page; the rows are then up to date as of the answer, and until it
    /// comes the list is loading, not empty.
    fn first_page(&mut self) -> Option<Ask> {
        let path = self.description.as_ref()?.path.clone();
        self.stale = false;
        self.load = RowsLoad::Pending;
        Some(Ask::new(Purpose::FirstPage, Request::List { path, cursor: None }))
    }
}

/// A page's records as rows, cells in the list view's column order. A record without a name
/// cannot be opened or told apart, so it gets no row (the server names every standalone record).
fn rows(description: Option<&RecordTypeDescription>, records: &[RecordBody]) -> Vec<RowState> {
    let columns = description.and_then(|description| description.list_view.as_ref());
    records
        .iter()
        .filter_map(|record| {
            let key = record.get(NAME_KEY)?.as_str()?.to_owned();
            let cells = columns
                .map(|view| {
                    view.columns
                        .iter()
                        .map(|column| record.get(&column.field).cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .unwrap_or_default();
            Some(RowState { key, cells })
        })
        .collect()
}
