// SPDX-License-Identifier: AGPL-3.0-only
//! The app: the shared state and the router built from it.

mod router;
mod state;

pub use router::app;
pub use state::{AppState, StartError};
