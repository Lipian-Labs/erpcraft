// SPDX-License-Identifier: AGPL-3.0-only
//! [`ScreenModel`]: what the views draw from and send to. The application's is
//! [`erpcraft_ui_model::Shell`]; the trait lets the views' tests put a scripted model in its
//! place, so a test of the drawing does not depend on the state machine's rules.

use erpcraft_ui_model::{Command, CommandError, Effect, Event, Shell, Snapshot};

/// The screens as data, as [`Shell`] offers them.
pub trait ScreenModel: 'static {
    /// Everything the open screen shows now.
    fn snapshot(&self) -> Snapshot;

    /// Takes a command; on `Ok` its effects must be run.
    ///
    /// # Errors
    /// [`CommandError`] when the open screen does not take the command now; nothing changed.
    fn dispatch(&mut self, command: Command) -> Result<Vec<Effect>, CommandError>;

    /// Takes the outcome of an effect, or a change the server announced; gives the effects that
    /// follow, which must be run as `dispatch`'s are.
    #[must_use]
    fn handle(&mut self, event: Event) -> Vec<Effect>;
}

impl ScreenModel for Shell {
    fn snapshot(&self) -> Snapshot {
        Shell::snapshot(self)
    }

    fn dispatch(&mut self, command: Command) -> Result<Vec<Effect>, CommandError> {
        Shell::dispatch(self, command)
    }

    fn handle(&mut self, event: Event) -> Vec<Effect> {
        Shell::handle(self, event)
    }
}
