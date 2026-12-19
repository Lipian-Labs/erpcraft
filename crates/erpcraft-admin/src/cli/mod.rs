// SPDX-License-Identifier: AGPL-3.0-only
//! The command line: what each command takes, how it is read, and the usage text.

mod command;
mod parse;
mod series_command;
mod sign_in_command;
mod usage;

pub use command::{
    AgentKeyCommand, AgentKeyRef, Command, DEFAULT_ROLE, NewAdminUser, NewAgentKeyRequest, UserRef,
};
pub use parse::{UsageError, parse};
pub use series_command::{SeriesCommand, SeriesSetRequest};
pub use sign_in_command::{
    CheckRequest, DEFAULT_LINK_DAYS, DirectoryRequest, MAX_LINK_DAYS, OpenLinkRequest,
    ProviderRequest, SignInCommand,
};
pub use usage::USAGE;
