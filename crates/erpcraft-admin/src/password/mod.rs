// SPDX-License-Identifier: AGPL-3.0-only
//! A new user's password, from a terminal without echo or from standard input.

mod read;
mod terminal;

pub use read::{CONFIRM_PROMPT, PROMPT, PasswordError, read_new_password};
pub use terminal::{SystemTerminal, Terminal};
