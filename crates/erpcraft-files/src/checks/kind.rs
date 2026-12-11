// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/core/doctype/file/file.py),
// Copyright (c) 2022, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! The kinds of file an upload may be: an allow-list, checked by name and by content.
//!
//! Frappe checks the extension against the site's `allowed_file_extensions`, and only when the
//! site set some (`File.validate_file_extension`). ERPCraft always checks, against a list of
//! [`FileKind`]s a deployment may narrow, and then checks that the content is that kind: binary
//! formats by their signature (the `infer` crate, MIT), text formats by being UTF-8 text with no
//! control characters but tab, line breaks and form feed, and no binary signature. A kind not on
//! the list cannot be allowed by configuration, because nothing would check its content.
//!
//! Deliberately not on the list: SVG and HTML (they can carry scripts), archives (they hide what
//! is inside), executables, and the binary CAD formats (DWG, binary STL), which need their own
//! checks.

/// A kind of file ERPCraft accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// PDF.
    Pdf,
    /// PNG image.
    Png,
    /// JPEG image.
    Jpeg,
    /// GIF image.
    Gif,
    /// WebP image.
    Webp,
    /// TIFF image.
    Tiff,
    /// Word document (Office Open XML).
    Docx,
    /// Excel workbook (Office Open XML).
    Xlsx,
    /// PowerPoint presentation (Office Open XML).
    Pptx,
    /// Word 97-2003 document.
    Doc,
    /// Excel 97-2003 workbook.
    Xls,
    /// OpenDocument text.
    Odt,
    /// OpenDocument spreadsheet.
    Ods,
    /// OpenDocument presentation.
    Odp,
    /// Plain text.
    Text,
    /// Comma-separated values.
    Csv,
    /// STEP 3D model (ISO 10303-21, text).
    Step,
    /// DXF drawing (the text form).
    Dxf,
}

/// How a kind's content is recognised.
enum Signature {
    /// `infer` recognises the content as this media type.
    Infer(&'static str),
    /// UTF-8 text with no binary signature.
    Text,
    /// Text whose first line, after a byte-order mark and white space, starts with this.
    TextStartingWith(&'static str),
    /// Text whose first two non-empty lines are `0` and `SECTION`, as a DXF file's are.
    DxfText,
}

impl FileKind {
    /// Every kind, the default allow-list.
    pub const ALL: [Self; 18] = [
        Self::Pdf,
        Self::Png,
        Self::Jpeg,
        Self::Gif,
        Self::Webp,
        Self::Tiff,
        Self::Docx,
        Self::Xlsx,
        Self::Pptx,
        Self::Doc,
        Self::Xls,
        Self::Odt,
        Self::Ods,
        Self::Odp,
        Self::Text,
        Self::Csv,
        Self::Step,
        Self::Dxf,
    ];

    /// The extensions a file of this kind may have, lower case, without the dot.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Pdf => &["pdf"],
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Gif => &["gif"],
            Self::Webp => &["webp"],
            Self::Tiff => &["tif", "tiff"],
            Self::Docx => &["docx"],
            Self::Xlsx => &["xlsx"],
            Self::Pptx => &["pptx"],
            Self::Doc => &["doc"],
            Self::Xls => &["xls"],
            Self::Odt => &["odt"],
            Self::Ods => &["ods"],
            Self::Odp => &["odp"],
            Self::Text => &["txt"],
            Self::Csv => &["csv"],
            Self::Step => &["step", "stp"],
            Self::Dxf => &["dxf"],
        }
    }

    /// The media type stored with the attachment and sent on download.
    pub fn content_type(self) -> &'static str {
        match self.signature() {
            Signature::Infer(media_type) => media_type,
            Signature::Text => match self {
                Self::Csv => "text/csv",
                _ => "text/plain",
            },
            Signature::TextStartingWith(_) => "model/step",
            Signature::DxfText => "image/vnd.dxf",
        }
    }

    fn signature(self) -> Signature {
        match self {
            Self::Pdf => Signature::Infer("application/pdf"),
            Self::Png => Signature::Infer("image/png"),
            Self::Jpeg => Signature::Infer("image/jpeg"),
            Self::Gif => Signature::Infer("image/gif"),
            Self::Webp => Signature::Infer("image/webp"),
            Self::Tiff => Signature::Infer("image/tiff"),
            Self::Docx => Signature::Infer(
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            Self::Xlsx => Signature::Infer(
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            Self::Pptx => Signature::Infer(
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            Self::Doc => Signature::Infer("application/msword"),
            Self::Xls => Signature::Infer("application/vnd.ms-excel"),
            Self::Odt => Signature::Infer("application/vnd.oasis.opendocument.text"),
            Self::Ods => Signature::Infer("application/vnd.oasis.opendocument.spreadsheet"),
            Self::Odp => Signature::Infer("application/vnd.oasis.opendocument.presentation"),
            Self::Text | Self::Csv => Signature::Text,
            Self::Step => Signature::TextStartingWith("ISO-10303-21;"),
            Self::Dxf => Signature::DxfText,
        }
    }

    /// The kind among `allowed` whose extensions include `extension` (lower case).
    pub(crate) fn for_extension(extension: &str, allowed: &[Self]) -> Option<Self> {
        allowed.iter().copied().find(|kind| kind.extensions().contains(&extension))
    }

    /// Whether `content` is a file of this kind.
    pub(crate) fn matches(self, content: &[u8]) -> bool {
        match self.signature() {
            Signature::Infer(media_type) => {
                infer::get(content).is_some_and(|found| found.mime_type() == media_type)
            }
            Signature::Text => plain_text(content).is_some(),
            Signature::TextStartingWith(start) => {
                plain_text(content).is_some_and(|text| text.trim_start().starts_with(start))
            }
            Signature::DxfText => plain_text(content).is_some_and(is_dxf),
        }
    }
}

/// `content` as text, without a byte-order mark, if it is UTF-8 with no control characters but
/// tab, line feed, carriage return and form feed, and no binary format recognises it.
fn plain_text(content: &[u8]) -> Option<&str> {
    if infer::get(content).is_some() {
        return None;
    }
    let text = std::str::from_utf8(content).ok()?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let clean = text.chars().all(|character| {
        !character.is_control() || matches!(character, '\t' | '\n' | '\r' | '\u{0C}')
    });
    clean.then_some(text)
}

/// Whether the first two non-empty lines are `0` and `SECTION`.
fn is_dxf(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.next() == Some("0") && lines.next() == Some("SECTION")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PDF: &[u8] = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0\0\x10JFIF\0";
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0";

    #[test]
    fn every_kind_has_extensions_and_a_content_type() {
        for kind in FileKind::ALL {
            assert!(!kind.extensions().is_empty(), "{kind:?}");
            assert!(kind.content_type().contains('/'), "{kind:?}");
        }
    }

    #[test]
    fn no_extension_belongs_to_two_kinds() {
        let mut seen = std::collections::HashSet::new();
        for kind in FileKind::ALL {
            for extension in kind.extensions() {
                assert!(seen.insert(*extension), "{extension} twice");
            }
        }
    }

    #[test]
    fn recognises_binary_formats_by_their_signature() {
        assert!(FileKind::Pdf.matches(PDF));
        assert!(FileKind::Png.matches(PNG));
        assert!(FileKind::Jpeg.matches(JPEG));
        assert!(FileKind::Gif.matches(GIF));
        assert!(!FileKind::Pdf.matches(PNG));
        assert!(!FileKind::Png.matches(b"just some text"));
    }

    #[test]
    fn recognises_text_and_refuses_binary_or_control_characters_as_text() {
        assert!(FileKind::Text.matches(b"line one\r\nline two\tend\n"));
        assert!(FileKind::Csv.matches("\u{FEFF}name,qty\nbracket,2\n".as_bytes()));
        assert!(!FileKind::Text.matches(PDF));
        assert!(!FileKind::Text.matches(b"nul\0inside"));
        assert!(!FileKind::Text.matches(b"escape \x1b[31m red"));
        assert!(!FileKind::Csv.matches(b"\xFF\xFE not utf-8"));
    }

    #[test]
    fn recognises_step_and_dxf_text() {
        assert!(FileKind::Step.matches(b"ISO-10303-21;\nHEADER;\nENDSEC;\n"));
        assert!(!FileKind::Step.matches(b"HEADER;\nISO-10303-21;\n"));
        assert!(FileKind::Dxf.matches(b"  0\r\nSECTION\r\n  2\r\nHEADER\r\n"));
        assert!(!FileKind::Dxf.matches(b"0\nTABLE\n"));
    }

    #[test]
    fn finds_kinds_by_extension_only_among_the_allowed() {
        assert_eq!(FileKind::for_extension("jpeg", &FileKind::ALL), Some(FileKind::Jpeg));
        assert_eq!(FileKind::for_extension("pdf", &[FileKind::Png]), None);
        assert_eq!(FileKind::for_extension("exe", &FileKind::ALL), None);
        assert_eq!(FileKind::for_extension("svg", &FileKind::ALL), None);
    }
}
