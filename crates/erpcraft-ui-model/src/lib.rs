// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's screens as data.
//!
//! [`Shell`] is the whole application's state: which screen is open and what it holds. It draws
//! nothing and talks to nobody. Three things go in and out:
//!
//! - [`Shell::snapshot`] gives a [`Snapshot`]: everything the open screen shows (its title, its
//!   fields with their values and states, its rows, the actions allowed now). A drawing layer
//!   paints it; a test, an accessibility layer or an agent reads it.
//! - [`Shell::dispatch`] takes a [`Command`]: what a user can do (type into a field, press an
//!   action, open a row). Buttons, the keyboard and an outside caller all send the same commands.
//! - Both `dispatch` and [`Shell::handle`] return [`Effect`]s: the requests the shell wants made
//!   (sign in, load a page, save a record). Whoever runs the shell makes them, with
//!   `erpcraft-client`, and gives each outcome back as an [`Event`] through `handle`.
//!
//! So the shell is a pure state machine: the same commands and events always give the same
//! snapshots and effects, on the desktop, in the browser and in a test with no window.
//!
//! The types re-exported here are the seam between the model and whatever draws it or runs it:
//! what is shown (`snapshot.rs`), what a user does (`command.rs`), the requests and their answers
//! (`request.rs`) and the two-factor values they carry (`two_factor.rs`). The state machine
//! itself lives in `shell/`.

use serde_json::{Map, Value};

mod command;
mod request;
mod shell;
mod snapshot;
mod two_factor;

pub use command::{Action, Command, CommandError};
/// Re-exported from `erpcraft-api`: how a tenant signs in, and why a sign-in through its provider
/// came back without a code; a stored record's version, as the server sends it (`ETag`) and a
/// write states it (`If-Match`); and the signed-in person's two-factor state (on or off, the
/// recovery codes left, whether the server can set it up or check a code from an app, and which
/// password a set-up needs).
pub use erpcraft_api::{
    ProviderSignInError, RecordVersion, SignInMethods, SignInProvider, SignInProviderKind,
    TwoFactorSetupProof, TwoFactorStatus,
};
pub use request::{
    Answer, ChangeKind, Credentials, Effect, Event, Failure, RecordTarget, Request, RequestId,
};
pub use shell::Shell;
pub use snapshot::{
    ActionState, ColumnState, FieldState, Notice, NoticeLevel, Route, RowState, SectionState,
    Snapshot, TableContent, TableState,
};
pub use two_factor::{
    OneTimeCode, RecoveryCodeList, SetUpProof, TwoFactorConfirm, TwoFactorSecret,
};

/// A record's body: a JSON object, its fields as its record type defines them.
pub type RecordBody = Map<String, Value>;
