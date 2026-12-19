// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-admin`, ERPCraft's set-up program: runs the migrations once, as their own step
//! (the server never runs them), creates tenants and their users, disables and enables a user,
//! sets a new password, makes and revokes agent keys, and sets how a tenant's users sign in through
//! their organisation's provider, and sets a numbering series' counter forward, each with its
//! audit row. The operations are this library, so they are tested against Postgres directly;
//! `main.rs` only connects them to the process. See the crate's README and `docs/setup.md`.

pub mod agent_key;
pub mod cli;
pub mod connect;
pub mod error;
pub mod exit;
pub mod migrate;
pub mod operator;
pub mod output;
pub mod password;
pub mod privileges;
pub mod series;
pub mod sign_in;
pub mod tenant;
pub mod user;

mod owner;
mod run;
mod time;

pub use error::AdminError;
pub use exit::Exit;
pub use run::{Console, Invocation, run};
