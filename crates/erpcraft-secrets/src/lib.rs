// SPDX-License-Identifier: AGPL-3.0-only
//! Secrets kept by reference (#92): the database names a secret, and a file of that name in the
//! configured folder (`ERPCRAFT_SECRETS_DIR`) holds it. The file is read each time it is needed,
//! so a secret that was changed (they expire) is used at once, without a restart.
//!
//! - [`read_secret`] reads a secret: a password or a client secret, as [`Secret`].
//! - [`read_certificates`] reads the PEM certificates a connection is to trust, by the same rules.
//!
//! The name is checked here, whatever the database holds, so it can never lead out of the folder.
//! No error holds the secret, and none says where the folder is.

mod error;
mod read;
mod secret;

pub use error::SecretError;
pub use read::{read_certificates, read_secret};
pub use secret::Secret;
