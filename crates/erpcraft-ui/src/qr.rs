// SPDX-License-Identifier: AGPL-3.0-only
//! The QR code drawn under a `scannable` field's input (the two-factor set-up's `otpauth://`
//! address), so an authenticator app takes the secret by scanning the screen. Black modules on
//! a white square with a quiet zone of four modules on every side, the same in the light and the
//! dark theme, since scanners read dark on light. Each module is a whole number of logical
//! pixels, at least four, and the whole code about 220 to 280 pixels for a typical address.
//!
//! The matrix is made from the snapshot's value every frame and drawn as one element per run of
//! dark modules in a row, placed absolutely in the square. It is never logged: neither it nor
//! the text it encodes has a `Debug` output.

use erpcraft_ui_model::FieldState;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, Pixels, Role, TestSupportExt as _, black, div, px, white};
use qrcode::{Color, EcLevel, QrCode};

use crate::ids::field_qr_code_id;
use crate::text;

/// Error-correction level M: about 15% of the code can be lost to glare or a blur and it still
/// reads, at a size a phone and a screen scanner both take.
const ERROR_CORRECTION: EcLevel = EcLevel::M;
/// The light modules around the code on each side, as ISO/IEC 18004 asks.
const QUIET_ZONE: u16 = 4;
/// The sides of the square that have a quiet zone across one dimension: left and right, or top
/// and bottom.
const SIDES: u16 = 2;
/// The side the whole code, quiet zone included, aims for, in logical pixels.
const TARGET_SIDE: u16 = 270;
/// The smallest side of one module, in logical pixels.
const MIN_MODULE: u16 = 4;

/// The modules of a QR code, without its quiet zone: `width` by `width`, row by row, `true`
/// for a dark one. No `Debug`, since it encodes what the field holds.
struct QrMatrix {
    width: u16,
    dark: Vec<bool>,
}

impl QrMatrix {
    /// The modules on each side.
    #[cfg(test)]
    fn width(&self) -> u16 {
        self.width
    }

    /// Whether the module in column `x` and row `y` is dark; `false` outside the code.
    #[cfg(test)]
    fn is_dark(&self, x: u16, y: u16) -> bool {
        let row_start = usize::from(y).checked_mul(usize::from(self.width));
        let index = row_start.and_then(|start| start.checked_add(usize::from(x)));
        let is_inside = x < self.width && y < self.width;
        is_inside && index.and_then(|index| self.dark.get(index)).copied().unwrap_or(false)
    }
}

/// A run of dark modules in one row: from column `start`, `len` modules long. No `Debug`: the
/// runs are the code.
#[derive(Clone, Copy)]
struct Run {
    row: u16,
    start: u16,
    len: u16,
}

/// The QR code of `text` at error-correction level M; `None` when it cannot be encoded (too
/// long for the largest code).
fn matrix(text: &str) -> Option<QrMatrix> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), ERROR_CORRECTION).ok()?;
    let width = u16::try_from(code.width()).ok()?;
    let dark = code.into_colors().into_iter().map(|color| color == Color::Dark).collect();
    Some(QrMatrix { width, dark })
}

/// The QR code drawn under `field`'s input, if the field is `scannable` and its value is text
/// that can be encoded; otherwise `None`, and the field is drawn as before.
pub(crate) fn field_code(field: &FieldState) -> Option<AnyElement> {
    if !field.scannable {
        return None;
    }
    let code = matrix(field.value.as_str()?)?;
    code_view(field_qr_code_id(&field.name), &code)
}

/// The side of one module and of the whole square, quiet zone included, in logical pixels, for
/// a code `width` modules wide: the whole module size that brings the square nearest
/// [`TARGET_SIDE`] without passing it, but never under [`MIN_MODULE`], so a wide code's square
/// is larger than the target.
fn layout(width: u16) -> Option<(u16, u16)> {
    let modules = width.checked_add(QUIET_ZONE.checked_mul(SIDES)?)?;
    let module = TARGET_SIDE.checked_div(modules)?.max(MIN_MODULE);
    let side = modules.checked_mul(module)?;
    Some((module, side))
}

/// The code as an element with the id `id`: a white square, the dark runs placed on it.
fn code_view(id: String, matrix: &QrMatrix) -> Option<AnyElement> {
    let (module, side) = layout(matrix.width)?;
    let runs =
        dark_runs(matrix).iter().map(|run| run_view(*run, module)).collect::<Option<Vec<Div>>>()?;
    let code = div()
        .id(id)
        .role(Role::Image)
        .test_support()
        .aria_label(text::QR_CODE_TEXT)
        .relative()
        .flex_none()
        .w(pixels(side))
        .h(pixels(side))
        .bg(white())
        .children(runs);
    Some(code.into_any_element())
}

/// One run of dark modules, placed past the quiet zone; `None` if a position overflows.
fn run_view(run: Run, module: u16) -> Option<Div> {
    let left = past_quiet_zone(run.start, module)?;
    let top = past_quiet_zone(run.row, module)?;
    let width = run.len.checked_mul(module)?;
    Some(div().absolute().left(left).top(top).w(pixels(width)).h(pixels(module)).bg(black()))
}

/// Where the module `modules` from the code's edge starts, past the quiet zone.
fn past_quiet_zone(modules: u16, module: u16) -> Option<Pixels> {
    QUIET_ZONE.checked_add(modules)?.checked_mul(module).map(pixels)
}

/// A whole number of logical pixels.
fn pixels(value: u16) -> Pixels {
    px(f32::from(value))
}

/// The runs of dark modules, row by row.
fn dark_runs(matrix: &QrMatrix) -> Vec<Run> {
    let width = usize::from(matrix.width);
    if width == 0 {
        return Vec::new();
    }
    (0..matrix.width)
        .zip(matrix.dark.chunks(width))
        .flat_map(|(row, modules)| row_runs(row, matrix.width, modules))
        .collect()
}

/// The runs of dark modules in the row `row` of a code `width` modules wide.
fn row_runs(row: u16, width: u16, modules: &[bool]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut start = None;
    // A light module past the end closes a run that reaches the edge.
    let ends = modules.iter().copied().chain(std::iter::once(false));
    for (column, dark) in (0..=width).zip(ends) {
        match (dark, start) {
            (true, None) => start = Some(column),
            (false, Some(first)) => {
                runs.push(Run { row, start: first, len: column.saturating_sub(first) });
                start = None;
            }
            (true, Some(_)) | (false, None) => {}
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::{MIN_MODULE, layout, matrix, row_runs};

    /// The corners of the three finder patterns of a version-1 code, 21 modules wide.
    const FINDER_CORNERS: [(u16, u16); 12] = [
        (0, 0),
        (6, 0),
        (0, 6),
        (6, 6),
        (14, 0),
        (20, 0),
        (14, 6),
        (20, 6),
        (0, 14),
        (6, 14),
        (0, 20),
        (6, 20),
    ];

    #[test]
    fn a_short_text_gives_a_version_1_code_with_its_finder_patterns() {
        let code = matrix("HELLO").expect("a code");
        assert_eq!(code.width(), 21);
        for (x, y) in FINDER_CORNERS {
            assert!(code.is_dark(x, y), "({x}, {y})");
        }
        // The separator inside each finder's corner is light.
        assert!(!code.is_dark(7, 7));
        assert!(!code.is_dark(21, 0), "outside the code");
    }

    #[test]
    fn a_text_too_long_for_any_code_gives_none() {
        assert!(matrix(&"a".repeat(3_000)).is_none());
    }

    #[test]
    fn a_typical_address_is_drawn_between_220_and_280_pixels() {
        // As the server writes it (erpcraft-auth, `otpauth_uri`), with a 32-character secret.
        let address = concat!(
            "otpauth://totp/ERPCraft:ana%40example.com",
            "?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=ERPCraft",
            "&algorithm=SHA1&digits=6&period=30",
        );
        let code = matrix(address).expect("a code");
        let (module, side) = layout(code.width()).expect("a layout");
        assert!(module >= MIN_MODULE, "{module}");
        assert!((220..=280).contains(&side), "{side}");
    }

    #[test]
    fn every_size_from_version_1_to_10_keeps_whole_modules_of_at_least_4_pixels() {
        // Versions 1 to 10 are 21 to 57 modules wide, in steps of 4.
        for width in (21_u16..=57).step_by(4) {
            let (module, side) = layout(width).expect("a layout");
            assert!(module >= MIN_MODULE, "{width}: {module}");
            assert!((220..=280).contains(&side), "{width}: {side}");
        }
    }

    #[test]
    fn a_row_gives_its_runs_of_dark_modules() {
        let row = [true, true, false, true, false, false, true];
        let runs: Vec<(u16, u16, u16)> =
            row_runs(3, 7, &row).iter().map(|run| (run.row, run.start, run.len)).collect();
        assert_eq!(runs, vec![(3, 0, 2), (3, 3, 1), (3, 6, 1)]);
    }
}
