// SPDX-License-Identifier: AGPL-3.0-only
//! [`SecretError`]: why a secret or a certificate file could not be read. No variant holds the
//! file's contents or the folder's path.

use std::io;

use thiserror::Error;
use tokio::task::JoinError;

/// Why a secret could not be read.
#[derive(Debug, Error)]
pub enum SecretError {
    /// Not a name a secret can have, so no file was looked for.
    #[error(
        "the secret's name is not one this server reads (1 to 128 letters, digits, dots, hyphens \
         and underscores, not starting with a dot)"
    )]
    BadName,
    /// The file is missing, or this server may not read it.
    #[error("the file of the secret {name} could not be read")]
    Unreadable {
        /// The secret's name.
        name: String,
        /// Why not; it names no path.
        #[source]
        source: io::Error,
    },
    /// The file is empty, longer than it may be, or not what it should hold.
    #[error("the file of the secret {name} is {problem}")]
    Unusable {
        /// The secret's name.
        name: String,
        /// What is wrong with it.
        problem: &'static str,
    },
    /// The reading task did not finish.
    #[error("reading a secret was interrupted")]
    Interrupted(#[source] JoinError),
}
