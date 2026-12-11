// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/core/doctype/file/exceptions.py, frappe/utils/file_manager.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT;
// Copyright (c) 2021, Frappe Technologies Pvt. Ltd. and Contributors, MIT (file_manager.py).
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The checks an upload passes before anything is stored: [`check_upload`].
//!
//! In order: the file name ([`check_file_name`]), the size (not empty, at most
//! [`UploadLimits::max_size`], Frappe's `check_max_file_size` and `MaxFileSizeReachedError`), the
//! extension (one of [`UploadLimits::allowed`], Frappe's `validate_file_extension` and
//! `FileTypeNotAllowed`), then the content (it is the kind its extension says). Then the content
//! is hashed. Each refusal is a [`CheckError`] of its own, with a message safe to show the user.
//!
//! The content is already in memory here: the API server (#65) must refuse a request body larger
//! than the limit before reading it, so an oversized upload never fills memory.

mod kind;
mod name;

use thiserror::Error;

use crate::digest::Sha256Digest;

pub use kind::FileKind;
pub use name::{MAX_FILE_NAME_LENGTH, NameError, check_file_name};

/// The default size limit: 25 MiB.
pub const DEFAULT_MAX_FILE_SIZE: u64 = 26_214_400;

/// Why an upload was refused at the boundary. Every message is safe to show the user.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CheckError {
    /// The file name breaks a rule.
    #[error(transparent)]
    Name(#[from] NameError),
    /// The file has no content.
    #[error("the file is empty")]
    Empty,
    /// The file is larger than the limit.
    #[error("the file is larger than the limit of {max} bytes")]
    TooLarge {
        /// The limit, in bytes.
        max: u64,
    },
    /// The file name has no extension, so its kind is unknown.
    #[error("the file name needs an extension, such as .pdf")]
    NoExtension,
    /// Files with this extension are not allowed.
    #[error("files of type .{extension} are not allowed")]
    TypeNotAllowed {
        /// The extension, lower case.
        extension: String,
    },
    /// The content is not the kind of file its extension says.
    #[error("the file's content is not a .{extension} file")]
    ContentMismatch {
        /// The extension, lower case.
        extension: String,
    },
}

/// What a deployment allows: the size limit and the kinds of file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadLimits {
    /// The largest file, in bytes.
    pub max_size: u64,
    /// The kinds allowed; every other extension is refused.
    pub allowed: Vec<FileKind>,
}

impl Default for UploadLimits {
    /// [`DEFAULT_MAX_FILE_SIZE`] and every [`FileKind`].
    fn default() -> Self {
        Self { max_size: DEFAULT_MAX_FILE_SIZE, allowed: FileKind::ALL.to_vec() }
    }
}

/// An upload that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedFile {
    /// The file name, as given.
    pub file_name: String,
    /// The kind of file it is.
    pub kind: FileKind,
    /// Its size in bytes.
    pub size: u64,
    /// The SHA-256 of its content.
    pub digest: Sha256Digest,
}

/// Checks an upload named `file_name` with `content` against `limits`, and hashes it. Hashing
/// and sniffing read the whole content, so async callers run this on a blocking thread.
///
/// # Errors
/// The first check that fails, as a [`CheckError`].
pub fn check_upload(
    file_name: &str,
    content: &[u8],
    limits: &UploadLimits,
) -> Result<CheckedFile, CheckError> {
    check_file_name(file_name)?;
    let size = check_size(content.len(), limits.max_size)?;
    let extension = extension_of(file_name)?;
    let Some(kind) = FileKind::for_extension(&extension, &limits.allowed) else {
        return Err(CheckError::TypeNotAllowed { extension });
    };
    if !kind.matches(content) {
        return Err(CheckError::ContentMismatch { extension });
    }
    let digest = Sha256Digest::of(content);
    Ok(CheckedFile { file_name: file_name.to_owned(), kind, size, digest })
}

/// The size of content `length` bytes long, refused if empty or over `max`.
fn check_size(length: usize, max: u64) -> Result<u64, CheckError> {
    // A length that does not fit in u64 is larger than any limit.
    let size = u64::try_from(length).map_err(|_| CheckError::TooLarge { max })?;
    if size == 0 {
        return Err(CheckError::Empty);
    }
    if size > max {
        return Err(CheckError::TooLarge { max });
    }
    Ok(size)
}

/// The extension of `file_name`, lower case: what follows the last dot.
fn extension_of(file_name: &str) -> Result<String, CheckError> {
    match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            Ok(extension.to_lowercase())
        }
        _ => Err(CheckError::NoExtension),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PDF: &[u8] = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n";

    fn limits(max_size: u64, allowed: &[FileKind]) -> UploadLimits {
        UploadLimits { max_size, allowed: allowed.to_vec() }
    }

    #[test]
    fn passes_a_good_file_and_hashes_it() {
        let checked = check_upload("Drawing.PDF", PDF, &UploadLimits::default()).unwrap();
        assert_eq!(checked.kind, FileKind::Pdf);
        assert_eq!(checked.size, 29);
        assert_eq!(checked.digest, Sha256Digest::of(PDF));
        assert_eq!(checked.file_name, "Drawing.PDF");
    }

    #[test]
    fn the_default_limit_is_25_mib() {
        // 25 × 1024 × 1024.
        assert_eq!(UploadLimits::default().max_size, 26_214_400);
    }

    #[test]
    fn refuses_a_file_over_the_limit_and_takes_one_at_the_limit() {
        assert_eq!(PDF.len(), 29);
        let at_limit = limits(29, &[FileKind::Pdf]);
        assert!(check_upload("a.pdf", PDF, &at_limit).is_ok());
        let under = limits(28, &[FileKind::Pdf]);
        assert_eq!(check_upload("a.pdf", PDF, &under), Err(CheckError::TooLarge { max: 28 }));
    }

    #[test]
    fn refuses_an_empty_file() {
        let refused = check_upload("a.txt", b"", &UploadLimits::default());
        assert_eq!(refused, Err(CheckError::Empty));
    }

    #[test]
    fn refuses_a_bad_name_before_anything_else() {
        let refused = check_upload("../a.pdf", b"", &UploadLimits::default());
        assert_eq!(refused, Err(CheckError::Name(NameError::PathSeparator)));
    }

    #[test]
    fn refuses_a_name_without_extension() {
        for name in ["README", "drawing."] {
            let refused = check_upload(name, PDF, &UploadLimits::default());
            assert!(
                matches!(refused, Err(CheckError::NoExtension | CheckError::Name(_))),
                "{name}: {refused:?}"
            );
        }
        let refused = check_upload("README", PDF, &UploadLimits::default());
        assert_eq!(refused, Err(CheckError::NoExtension));
    }

    #[test]
    fn refuses_an_extension_not_on_the_list() {
        for (name, extension) in [("tool.exe", "exe"), ("logo.SVG", "svg"), ("page.html", "html")] {
            let refused = check_upload(name, PDF, &UploadLimits::default());
            let expected = CheckError::TypeNotAllowed { extension: extension.to_owned() };
            assert_eq!(refused, Err(expected), "{name}");
        }
        let only_images = limits(DEFAULT_MAX_FILE_SIZE, &[FileKind::Png]);
        let refused = check_upload("a.pdf", PDF, &only_images);
        assert_eq!(refused, Err(CheckError::TypeNotAllowed { extension: "pdf".to_owned() }));
    }

    #[test]
    fn refuses_content_that_is_not_what_the_name_says() {
        let refused = check_upload("invoice.pdf", b"MZ\x90\0 not a pdf", &UploadLimits::default());
        assert_eq!(refused, Err(CheckError::ContentMismatch { extension: "pdf".to_owned() }));
        let refused = check_upload("notes.txt", PDF, &UploadLimits::default());
        assert_eq!(refused, Err(CheckError::ContentMismatch { extension: "txt".to_owned() }));
    }
}
