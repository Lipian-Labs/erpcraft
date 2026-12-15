// SPDX-License-Identifier: AGPL-3.0-only
//! A secret kept by reference: the database names it, and a file of that name in the configured
//! folder holds it. The file is read each time it is needed, so a secret that was changed (they
//! expire) is used at once, without a restart.
//!
//! The name is checked again here, whatever the database holds, so it can never lead out of the
//! folder. No error holds the secret, and none says where the folder is.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use erpcraft_oidc::ClientSecret;
use thiserror::Error;
use tokio::task::{JoinError, spawn_blocking};

/// The longest name of a secret, in bytes.
const MAX_NAME_BYTES: usize = 128;

/// The largest secret file taken, in bytes.
const MAX_FILE_BYTES: usize = 4_096;

/// How much of a file is read: one byte more than is taken, to tell a file that is too long from
/// one that just fits.
const READ_LIMIT: u64 = 4_097;

/// Why a secret could not be read.
#[derive(Debug, Error)]
pub(crate) enum SecretError {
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
    /// The file is empty, longer than a secret is, or not text.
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

/// The secret `name`, from its file in `folder`: the file's text without the line break at its
/// end.
///
/// # Errors
/// [`SecretError`].
pub(super) async fn read_secret(folder: &Path, name: &str) -> Result<ClientSecret, SecretError> {
    if !is_secret_name(name) {
        return Err(SecretError::BadName);
    }
    let (path, name) = (folder.join(name), name.to_owned());
    spawn_blocking(move || read_file(&path, name)).await.map_err(SecretError::Interrupted)?
}

/// Whether `name` can only be a file directly in the folder.
fn is_secret_name(name: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_');
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && name.bytes().all(allowed)
}

fn read_file(path: &Path, name: String) -> Result<ClientSecret, SecretError> {
    let mut bytes = Vec::with_capacity(MAX_FILE_BYTES);
    let read = File::open(path).and_then(|file| file.take(READ_LIMIT).read_to_end(&mut bytes));
    if let Err(source) = read {
        return Err(SecretError::Unreadable { name, source });
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(SecretError::Unusable { name, problem: "too long" });
    }
    let Ok(mut text) = String::from_utf8(bytes) else {
        return Err(SecretError::Unusable { name, problem: "not UTF-8 text" });
    };
    text.truncate(text.trim_end_matches(['\r', '\n']).len());
    if text.trim().is_empty() {
        return Err(SecretError::Unusable { name, problem: "empty" });
    }
    Ok(ClientSecret::new(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_can_never_leave_the_folder() {
        let (longest, longer) = ("x".repeat(128), "x".repeat(129));
        for name in ["entra", "entra-client-secret", "a.b_c-1", &longest] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in [
            "",
            ".",
            "..",
            ".hidden",
            "../entra",
            "a/b",
            "a\\b",
            "/etc/passwd",
            "C:entra",
            "entra:stream",
            "a b",
            "a\0",
            "é",
            &longer,
        ] {
            assert!(!is_secret_name(name), "{name:?}");
        }
    }

    #[tokio::test]
    async fn a_missing_file_is_named_without_its_folder() {
        let folder = Path::new("no-such-folder-of-secrets");
        let error = read_secret(folder, "entra").await.unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(matches!(error, SecretError::Unreadable { .. }), "{shown}");
        assert!(shown.contains("entra") && !shown.contains("no-such-folder"), "{shown}");
        assert!(matches!(read_secret(folder, "../entra").await, Err(SecretError::BadName)));
    }
}
