// SPDX-License-Identifier: AGPL-3.0-only
//! `user create`, `user disable`, `user enable` and `user reset-password`.

mod audit;
mod create;
mod find;
mod reset;
mod roles;
mod switch;

pub use create::create_user;
pub use find::UserAccount;
pub(crate) use find::{find_user, parse_email};
pub use reset::reset_password;
pub use switch::{Switched, disable_user, enable_user};
