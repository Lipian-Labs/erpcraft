// SPDX-License-Identifier: AGPL-3.0-only
//! The command line: what each command takes, how it is read, and the usage text.

mod command;
mod parse;
mod usage;

pub use command::{
    AgentKeyCommand, AgentKeyRef, Command, DEFAULT_ROLE, NewAdminUser, NewAgentKeyRequest, UserRef,
};
pub use parse::{UsageError, parse};
pub use usage::USAGE;
