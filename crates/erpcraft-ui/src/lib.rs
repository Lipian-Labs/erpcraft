// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's screens drawn with GPUI (through GPUI Kit).
//!
//! The screens themselves are data in `erpcraft-ui-model`: a [`erpcraft_ui_model::Shell`] says
//! what the open screen shows ([`erpcraft_ui_model::Snapshot`]), takes what the user does
//! ([`erpcraft_ui_model::Command`]) and asks for requests ([`erpcraft_ui_model::Effect`]). This
//! crate only draws and listens:
//!
//! - [`Screens`] is the root view. Every frame it draws the model's snapshot: the title, a busy
//!   indicator, the notice, the sections of fields (an input picked by each field's type, and a
//!   QR code under a `scannable` one), the table, and the actions as a toolbar.
//! - Every interaction is a command through [`Screens::dispatch`]: typing is `SetField`, a
//!   button is `Invoke`, a row clicked or entered is `OpenRow`, Enter on the sign-in form is
//!   `Invoke(SignInWithDirectory)` when the form offers that enabled, else `Invoke(SignIn)`; on the
//!   two-factor screen it is the step's set-up or confirm, when it offers exactly one of them. A
//!   refused command is shown, never dropped.
//! - The requests are made by a [`Backend`] the program supplies; each outcome comes back to the
//!   model as an [`erpcraft_ui_model::Event`] through [`Screens::handle`].
//!
//! The crate names no runtime, no network and no native-only API, so the same views can build
//! for the browser (`wasm32-unknown-unknown`): the desktop program (`erpcraft-desktop`) supplies
//! a backend over `erpcraft-client` and tokio.

mod backend;
mod draw;
mod ids;
mod model;
mod qr;
mod screens;
mod text;
mod widgets;

pub use backend::{Backend, Outcome, PendingOutcome};
pub use ids::{
    BUSY_ID, EMPTY_TABLE_ID, MORE_ROWS_ID, NOTICE_ID, REFUSAL_ID, ROW_ID, TITLE_ID, action_id,
    field_error_id, field_id, field_qr_code_id,
};
pub use model::ScreenModel;
pub use screens::Screens;
