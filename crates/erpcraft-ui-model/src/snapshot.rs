// SPDX-License-Identifier: AGPL-3.0-only
//! What a drawing layer paints: the open screen's [`Snapshot`], its fields, rows and actions.

use std::fmt;

use erpcraft_api::FieldKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Action;

/// What `Debug` prints in place of a value that must not be logged.
const REDACTED: &str = "[redacted]";

/// Which screen is open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "screen", rename_all = "snake_case")]
pub enum Route {
    /// The sign-in form.
    SignIn,
    /// The record types the user may see: the shell's home.
    Home,
    /// The list of one record type's records.
    List {
        /// The record type's name (`company`).
        record_type: String,
    },
    /// One record's form.
    Form {
        /// The record type's name.
        record_type: String,
        /// The record's name, or `None` for a record being created and for a single record
        /// type's one record, which has no name.
        name: Option<String>,
    },
    /// The signed-in person's two-factor sign-in: turn it on, get new recovery codes, turn it
    /// off.
    TwoFactor,
}

/// Everything the open screen shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The screen.
    pub route: Route,
    /// Its title, as a window or a page would show it.
    pub title: String,
    /// True while a request the screen is waiting for is out; inputs are then not taken.
    pub busy: bool,
    /// What the screen has to tell the user (a refusal, a saved notice), if anything.
    pub notice: Option<Notice>,
    /// The inputs, in order: the sign-in form's, or a record form's by section.
    pub sections: Vec<SectionState>,
    /// The rows, on a screen that lists something.
    pub table: Option<TableState>,
    /// What can be done now, in the order a toolbar would show it.
    pub actions: Vec<ActionState>,
}

/// A message to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// How it should be shown.
    pub level: NoticeLevel,
    /// The text, safe to show.
    pub text: String,
}

/// How serious a [`Notice`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    /// Something worked.
    Info,
    /// Something was refused or failed.
    Error,
}

/// A group of inputs under one heading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionState {
    /// The heading, if the section has one.
    pub label: Option<String>,
    /// The inputs.
    pub fields: Vec<FieldState>,
}

/// One input and what it holds now. Its `Debug` output leaves the value out when the field is
/// `secret` or `sensitive`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldState {
    /// The field's name: what [`Command::SetField`](crate::Command::SetField) names.
    pub name: String,
    /// Its label.
    pub label: String,
    /// Its type, so the drawing layer picks the input and formats the value.
    pub kind: FieldKind,
    /// Its value: exactly what [`Command::SetField`](crate::Command::SetField) last put there,
    /// else the value the record holds (`null` when empty). A value the field's type does not
    /// take is still shown, with `error` saying why. A secret is never put here: a password
    /// field's value is always `null` in a snapshot. The one exception is the two-factor
    /// screen's, whose read-only fields show the secret for the authenticator app while a
    /// set-up waits for its first code, and the recovery codes in the one state that shows them:
    /// they must be drawn to be copied. The screen drops them the moment that state is left
    /// (another state, Back, Sign out, a session that ended), and so does every later snapshot.
    /// Those fields are `sensitive`.
    pub value: Value,
    /// Whether it must be filled before the form can be saved.
    pub required: bool,
    /// Whether the user may not change it (the record type says so, or the user's rights do).
    pub read_only: bool,
    /// Whether its text must not be shown as typed (a password).
    pub secret: bool,
    /// Whether its value, though shown, must not be logged or printed (the two-factor secret, its
    /// address, the recovery codes).
    #[serde(default)]
    pub sensitive: bool,
    /// Whether the value is also drawn as a QR code for an authenticator app to scan (the
    /// two-factor set-up's `otpauth://` address).
    #[serde(default)]
    pub scannable: bool,
    /// What is wrong with its value, if the form or the server said so. A form is not saved
    /// while a value it holds fails its field's type.
    pub error: Option<String>,
}

impl fmt::Debug for FieldState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_hidden = self.secret || self.sensitive;
        let value: &dyn fmt::Debug = if is_hidden { &REDACTED } else { &self.value };
        formatter
            .debug_struct("FieldState")
            .field("name", &self.name)
            .field("label", &self.label)
            .field("kind", &self.kind)
            .field("value", value)
            .field("required", &self.required)
            .field("read_only", &self.read_only)
            .field("secret", &self.secret)
            .field("sensitive", &self.sensitive)
            .field("scannable", &self.scannable)
            .field("error", &self.error)
            .finish()
    }
}

/// The rows of a list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableState {
    /// The columns.
    pub columns: Vec<ColumnState>,
    /// The rows loaded so far, in the server's order.
    pub rows: Vec<RowState>,
    /// Whether the server has more rows than are loaded.
    pub has_more: bool,
    /// Which of loading, empty, rows or failed the table is in. A drawing layer says the list
    /// is empty only for [`TableContent::Empty`], never while the rows are still coming.
    pub content: TableContent,
}

/// What a [`TableState`] has to show, so a list still loading is not taken for an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableContent {
    /// No rows, and no load of them has finished since they were last asked for: the first
    /// load, or a reload of a list that had none. The screen is `busy` meanwhile.
    Loading,
    /// The last load finished and gave no rows (or the last row was deleted since).
    Empty,
    /// `rows` holds rows to show, whether or not a reload is out or the last one failed.
    Rows,
    /// No rows, and the last load of them failed; the notice says why.
    Failed,
}

/// A column of a [`TableState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnState {
    /// The field the column shows.
    pub field: String,
    /// Its heading.
    pub label: String,
    /// Its type.
    pub kind: FieldKind,
}

/// A row of a [`TableState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RowState {
    /// What [`Command::OpenRow`](crate::Command::OpenRow) names: a record's name, or a record type's on the home screen.
    pub key: String,
    /// The cells, one per column, in the columns' order.
    pub cells: Vec<Value>,
}

/// Something that can be done on the open screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionState {
    /// The action.
    pub action: Action,
    /// Its label.
    pub label: String,
    /// False when it is shown but cannot be used now (nothing changed, a request is out).
    pub enabled: bool,
}
