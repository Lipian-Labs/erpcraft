// SPDX-License-Identifier: AGPL-3.0-only
//! Two-factor sign-in (#23), as this server serves it: the five routes of a person's own factor
//! (`routes.rs`), who may ask them (`caller.rs`: a signed-in person's access token, never an API
//! key), the server's two-factor key read from the folder of secrets when it is needed
//! (`key.rs`), and what this server refuses on its own (`refusal.rs`). The factor itself (the
//! TOTP secret derived from the key, the codes, the limits, the sessions it ends) is
//! erpcraft-auth's; nothing of it is re-implemented here.
//!
//! The sign-in routes (`crate::auth`) take the code too: they read the key through [`CodeKey`]
//! only when a code came, and turn erpcraft-auth's refusal of a code it could not check into
//! [`TwoFactorRefusal::CodeUnchecked`], with why the key was missing for the log.

mod caller;
mod key;
mod refusal;
mod routes;

pub(crate) use key::CodeKey;
pub(crate) use refusal::TwoFactorRefusal;
pub(crate) use routes::two_factor_routes;
