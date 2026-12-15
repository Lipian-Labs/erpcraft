// SPDX-License-Identifier: AGPL-3.0-only
//! Reading a secret's file, or a file of certificates, by its name in the folder.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use tokio::task::spawn_blocking;
use zeroize::Zeroizing;

use crate::error::SecretError;
use crate::secret::Secret;

/// The longest name of a secret, in bytes.
const MAX_NAME_BYTES: usize = 128;

/// The largest secret file taken, in bytes.
const MAX_SECRET_BYTES: usize = 4_096;

/// The largest certificate file taken, in bytes: a CA bundle of a few dozen certificates.
const MAX_CERTIFICATE_BYTES: usize = 262_144;

/// What a file of certificates must hold at least once.
const PEM_CERTIFICATE: &str = "-----BEGIN CERTIFICATE-----";

/// The secret `name`, from its file in `folder`: the file's text without the line break at its
/// end. At most 4 KiB.
///
/// # Errors
/// [`SecretError`].
pub async fn read_secret(folder: &Path, name: &str) -> Result<Secret, SecretError> {
    let mut text = read_text(folder, name, MAX_SECRET_BYTES).await?;
    let kept = text.trim_end_matches(['\r', '\n']).len();
    text.truncate(kept);
    if text.trim().is_empty() {
        return Err(SecretError::Unusable { name: name.to_owned(), problem: "empty" });
    }
    // The text moves into the secret; what is left behind is empty.
    Ok(Secret::new(std::mem::take(&mut *text)))
}

/// The certificates of the file `name` in `folder`, as PEM bytes, to trust for one connection.
/// At most 256 KiB, and at least one `CERTIFICATE` block; the blocks themselves are read by the
/// TLS library that takes them.
///
/// # Errors
/// [`SecretError`].
pub async fn read_certificates(folder: &Path, name: &str) -> Result<Vec<u8>, SecretError> {
    let text = read_text(folder, name, MAX_CERTIFICATE_BYTES).await?;
    if !text.contains(PEM_CERTIFICATE) {
        return Err(SecretError::Unusable {
            name: name.to_owned(),
            problem: "not PEM certificates",
        });
    }
    Ok(std::mem::take(&mut *text).into_bytes())
}

/// The text of the file `name` in `folder`, of at most `limit` bytes, wiped from memory when
/// dropped.
async fn read_text(
    folder: &Path,
    name: &str,
    limit: usize,
) -> Result<Zeroizing<String>, SecretError> {
    if !is_secret_name(name) {
        return Err(SecretError::BadName);
    }
    let (path, name) = (folder.join(name), name.to_owned());
    spawn_blocking(move || read_file(&path, name, limit)).await.map_err(SecretError::Interrupted)?
}

/// Whether `name` can only be a file directly in the folder.
fn is_secret_name(name: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_');
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('.')
        && name.bytes().all(allowed)
}

fn read_file(path: &Path, name: String, limit: usize) -> Result<Zeroizing<String>, SecretError> {
    // One byte more than is taken, to tell a file that is too long from one that just fits.
    let read_limit = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut bytes = Vec::with_capacity(limit.min(MAX_SECRET_BYTES));
    let read = File::open(path).and_then(|file| file.take(read_limit).read_to_end(&mut bytes));
    if let Err(source) = read {
        return Err(SecretError::Unreadable { name, source });
    }
    if bytes.len() > limit {
        return Err(SecretError::Unusable { name, problem: "too long" });
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => Zeroizing::new(text),
        Err(refused) => {
            drop(Zeroizing::new(refused.into_bytes()));
            return Err(SecretError::Unusable { name, problem: "not UTF-8 text" });
        }
    };
    if text.trim().is_empty() {
        return Err(SecretError::Unusable { name, problem: "empty" });
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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
        assert!(matches!(read_certificates(folder, "../ca").await, Err(SecretError::BadName)));
    }

    /// A folder of its own for one test, under the system's temporary folder.
    fn folder(test: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "erpcraft-secrets-{test}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[tokio::test]
    async fn a_secret_is_the_file_without_its_last_line_break() {
        let folder = folder("secret");
        std::fs::write(folder.join("bind"), "pa ss\r\n").unwrap();
        std::fs::write(folder.join("blank"), " \n").unwrap();
        std::fs::write(folder.join("long"), "x".repeat(4_097)).unwrap();
        std::fs::write(folder.join("fits"), "x".repeat(4_096)).unwrap();
        std::fs::write(folder.join("binary"), [0xff, 0xfe]).unwrap();
        assert_eq!(read_secret(&folder, "bind").await.unwrap().expose(), "pa ss");
        assert_eq!(read_secret(&folder, "fits").await.unwrap().expose().len(), 4_096);
        for (name, problem) in [("blank", "empty"), ("long", "too long"), ("binary", "not UTF-8")] {
            let error = read_secret(&folder, name).await.unwrap_err();
            assert!(error.to_string().contains(problem), "{name}: {error}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[tokio::test]
    async fn certificates_are_pem_of_at_most_256_kib() {
        let folder = folder("certificates");
        let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
        std::fs::write(folder.join("ca.pem"), pem).unwrap();
        std::fs::write(folder.join("key.pem"), "-----BEGIN PRIVATE KEY-----\n").unwrap();
        let large = format!("{pem}{}", "x".repeat(262_144));
        std::fs::write(folder.join("large.pem"), large).unwrap();
        assert_eq!(read_certificates(&folder, "ca.pem").await.unwrap(), pem.as_bytes());
        for (name, problem) in [("key.pem", "not PEM certificates"), ("large.pem", "too long")] {
            let error = read_certificates(&folder, name).await.unwrap_err();
            assert!(error.to_string().contains(problem), "{name}: {error}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
