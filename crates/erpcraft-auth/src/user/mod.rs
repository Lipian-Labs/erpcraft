// SPDX-License-Identifier: AGPL-3.0-only
//! Users: a new user's details and their checks, and the service methods that create, protect
//! and disable users (on [`crate::AuthService`]).

mod email;
mod field_error;
mod profile;
mod store;

pub use email::Email;
pub use field_error::UserFieldError;
pub use profile::{NewUser, UserType};
pub use store::PreparedPassword;
