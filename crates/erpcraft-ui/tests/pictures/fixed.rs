// SPDX-License-Identifier: AGPL-3.0-only
//! The model and the backend a picture is drawn from: one snapshot that never changes, and no
//! requests.

use erpcraft_ui::{Backend, PendingOutcome, ScreenModel};
use erpcraft_ui_model::{Command, CommandError, Effect, Event, Failure, Snapshot};

/// Shows its snapshot, whatever it is sent.
pub struct FixedModel(pub Snapshot);

impl ScreenModel for FixedModel {
    fn snapshot(&self) -> Snapshot {
        self.0.clone()
    }

    fn dispatch(&mut self, _: Command) -> Result<Vec<Effect>, CommandError> {
        Ok(Vec::new())
    }

    fn handle(&mut self, _: Event) -> Vec<Effect> {
        Vec::new()
    }
}

/// Reaches no server. It is never asked to: [`FixedModel`] gives no effects.
pub struct IdleBackend;

impl Backend for IdleBackend {
    fn run(&self, _: Effect) -> PendingOutcome {
        Box::pin(std::future::ready(Err(Failure::Unreachable)))
    }
}
