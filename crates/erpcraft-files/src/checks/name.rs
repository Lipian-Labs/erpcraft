// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py,
// frappe/core/doctype/file/utils.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The rules for a file name a user gives.
//!
//! Frappe strips `/` from a file name (`File.set_file_name`), refuses the path separator
//! (`File.get_full_path`) and replaces `/ \ % ? #` before using a name on disk
//! (`get_safe_file_name`). ERPCraft never uses the name as a path (content is stored by digest),
//! but the name travels to other people's computers on download, so it refuses rather than
//! repairs, and is stricter: no path separator of either kind, no control or invisible
//! direction-changing character, no leading dot (hidden files, `.` and `..`), no leading or
//! trailing white space or trailing dot (Windows drops them, so the saved file would differ),
//! none of the characters Windows refuses in a name, no name Windows reserves for a device, and
//! at most [`MAX_FILE_NAME_LENGTH`] characters. Each refusal is a [`NameError`] of its own.

use thiserror::Error;

/// Longest file name, in characters: the length of the `file_name` field.
pub const MAX_FILE_NAME_LENGTH: usize = 140;

/// Characters Windows refuses in a file name, beyond the separators and control characters.
const WINDOWS_FORBIDDEN: [char; 7] = ['<', '>', ':', '"', '|', '?', '*'];

/// Invisible characters that change the direction text is shown in, so `invoice\u{202E}fdp.exe`
/// would look like `invoiceexe.pdf` (Unicode's bidirectional formatting characters).
const DIRECTION_CHARACTERS: [char; 12] = [
    '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
];

/// Names Windows keeps for devices, whatever the extension (`con.txt` is the console too).
const WINDOWS_DEVICE_NAMES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

/// The digits after `COM` and `LPT` that make a device name.
const WINDOWS_PORT_DIGITS: [&str; 13] =
    ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "\u{00B9}", "\u{00B2}", "\u{00B3}"];

/// Why a file name was refused. Every message is safe to show the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NameError {
    /// No name at all.
    #[error("the file needs a name")]
    Empty,
    /// More than [`MAX_FILE_NAME_LENGTH`] characters.
    #[error("the file name is longer than {max} characters")]
    TooLong {
        /// The limit.
        max: usize,
    },
    /// A `/` or `\`.
    #[error("the file name may not contain / or \\")]
    PathSeparator,
    /// A control character, or an invisible one that changes the text's direction.
    #[error("the file name contains a control or invisible character")]
    ControlCharacter,
    /// One of `< > : " | ? *`.
    #[error("the file name may not contain {0}")]
    ForbiddenCharacter(char),
    /// Starts with a dot (`.`, `..`, hidden files).
    #[error("the file name may not start with a dot")]
    LeadingDot,
    /// Starts or ends with white space.
    #[error("the file name may not start or end with a space")]
    Untrimmed,
    /// Ends with a dot.
    #[error("the file name may not end with a dot")]
    TrailingDot,
    /// A name Windows keeps for a device (`CON`, `NUL`, `COM1`, `LPT1`...), with any extension.
    #[error("the file name is reserved by Windows")]
    ReservedName,
}

/// Checks a file name a user gave.
///
/// # Errors
/// The first rule `name` breaks, as a [`NameError`].
pub fn check_file_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_FILE_NAME_LENGTH {
        return Err(NameError::TooLong { max: MAX_FILE_NAME_LENGTH });
    }
    check_characters(name)?;
    if name.starts_with('.') {
        return Err(NameError::LeadingDot);
    }
    if name.trim() != name {
        return Err(NameError::Untrimmed);
    }
    if name.ends_with('.') {
        return Err(NameError::TrailingDot);
    }
    if is_windows_device(name) {
        return Err(NameError::ReservedName);
    }
    Ok(())
}

fn check_characters(name: &str) -> Result<(), NameError> {
    for character in name.chars() {
        if character == '/' || character == '\\' {
            return Err(NameError::PathSeparator);
        }
        if character.is_control() || DIRECTION_CHARACTERS.contains(&character) {
            return Err(NameError::ControlCharacter);
        }
        if WINDOWS_FORBIDDEN.contains(&character) {
            return Err(NameError::ForbiddenCharacter(character));
        }
    }
    Ok(())
}

/// Whether the part before the first dot, trailing spaces aside, is a Windows device name.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let upper = stem.to_ascii_uppercase();
    if WINDOWS_DEVICE_NAMES.contains(&upper.as_str()) {
        return true;
    }
    ["COM", "LPT"].into_iter().any(|port| {
        upper.strip_prefix(port).is_some_and(|digit| WINDOWS_PORT_DIGITS.contains(&digit))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_names() {
        for name in [
            "drawing.pdf",
            "Supplier invoice 2026-12 (copy).PDF",
            "50% draft #2.xlsx",
            "Zeichnung Blech für Gehäuse.dxf",
            "图纸.step",
            "a.b.c.txt",
            "console.txt",
            "COM10.csv",
        ] {
            assert_eq!(check_file_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn accepts_a_name_of_the_longest_length_and_refuses_one_more() {
        // 136 two-byte characters and ".pdf": 140 characters, 276 bytes.
        let longest = format!("{}.pdf", "é".repeat(136));
        assert_eq!(check_file_name(&longest), Ok(()));
        let too_long = format!("x{longest}");
        assert_eq!(check_file_name(&too_long), Err(NameError::TooLong { max: 140 }));
    }

    #[test]
    fn refuses_each_rule_with_its_own_error() {
        for (name, expected) in [
            ("", NameError::Empty),
            ("../etc/passwd", NameError::PathSeparator),
            ("dir/file.pdf", NameError::PathSeparator),
            ("dir\\file.pdf", NameError::PathSeparator),
            ("bad\0name.pdf", NameError::ControlCharacter),
            ("line\nbreak.pdf", NameError::ControlCharacter),
            ("del\u{7f}.pdf", NameError::ControlCharacter),
            ("invoice\u{202E}fdp.exe", NameError::ControlCharacter),
            ("what?.pdf", NameError::ForbiddenCharacter('?')),
            ("c:drawing.pdf", NameError::ForbiddenCharacter(':')),
            ("a<b>.pdf", NameError::ForbiddenCharacter('<')),
            ("quote\".pdf", NameError::ForbiddenCharacter('"')),
            ("pipe|.pdf", NameError::ForbiddenCharacter('|')),
            ("star*.pdf", NameError::ForbiddenCharacter('*')),
            (".htaccess", NameError::LeadingDot),
            ("..", NameError::LeadingDot),
            (" drawing.pdf", NameError::Untrimmed),
            ("drawing.pdf ", NameError::Untrimmed),
            ("drawing.pdf.", NameError::TrailingDot),
        ] {
            assert_eq!(check_file_name(name), Err(expected), "{name:?}");
        }
    }

    #[test]
    fn refuses_windows_device_names_with_any_extension_and_case() {
        for name in
            ["CON", "con.txt", "Nul.tar.gz", "aux .pdf", "COM1.pdf", "lpt9.csv", "COM\u{00B9}.txt"]
        {
            assert_eq!(check_file_name(name), Err(NameError::ReservedName), "{name}");
        }
    }
}
