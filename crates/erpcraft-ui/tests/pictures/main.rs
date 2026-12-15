// SPDX-License-Identifier: AGPL-3.0-only
//! Draws each screen in the light and the dark theme, without a display, and saves it as a PNG
//! to look at: `cargo test -p erpcraft-ui --test pictures`. It fails when a screen cannot be
//! drawn or comes out blank; it never compares pixels with stored images.
//!
//! The target has no test harness and is left out of `cargo test --workspace`: it needs a
//! headless renderer, which GPUI has on Linux and macOS only.

mod error;
mod fixed;
mod screens;
#[path = "../snapshots/mod.rs"]
mod snapshots;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use erpcraft_ui::Screens;
use erpcraft_ui_model::Snapshot;
use gpui_kit::assets::Assets;
use gpui_kit::base::Root;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::platform::{current_headless_renderer, current_platform};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, HeadlessAppContext, px, size};

use crate::error::PictureError;
use crate::fixed::{FixedModel, IdleBackend};

/// The environment variable naming the folder the pictures go to.
const FOLDER_VARIABLE: &str = "ERPCRAFT_PICTURES_DIR";
/// The folder under Cargo's own for test files, when the variable is not set.
const DEFAULT_FOLDER: &str = "pictures";
/// The window's width and height, in logical pixels.
const WINDOW_WIDTH: f32 = 1024.;
const WINDOW_HEIGHT: f32 = 768.;
/// Bytes per pixel of a captured image: red, green, blue, alpha.
const PIXEL_BYTES: usize = 4;

fn main() -> Result<(), PictureError> {
    require_renderer()?;
    let folder = pictures_folder()?;
    for (screen, snapshot) in screens::all() {
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            let picture = format!("{screen}-{}", theme.name());
            save_picture(&picture, snapshot.clone(), theme, &folder)?;
        }
    }
    Ok(())
}

/// Checks that this machine can draw without a display. Asked before anything else, so that a
/// platform with no headless renderer gets an answer saying what to do about it.
fn require_renderer() -> Result<(), PictureError> {
    match current_headless_renderer() {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(PictureError::NoRenderer),
        Err(source) => Err(PictureError::RendererFailed { source: source.into() }),
    }
}

/// The folder the pictures go to, made if it is missing.
fn pictures_folder() -> Result<PathBuf, PictureError> {
    let folder = std::env::var_os(FOLDER_VARIABLE)
        .filter(|value| !value.is_empty())
        .map_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join(DEFAULT_FOLDER), PathBuf::from);
    match std::fs::create_dir_all(&folder) {
        Ok(()) => Ok(folder),
        Err(source) => Err(PictureError::Folder { folder, source }),
    }
}

/// Draws `snapshot` in `theme` and saves it as `<picture>.png` in `folder`.
fn save_picture(
    picture: &str,
    snapshot: Snapshot,
    theme: ThemeMode,
    folder: &Path,
) -> Result<(), PictureError> {
    let mut cx = context(theme);
    let window: AnyWindowHandle = cx
        .open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), |window, cx| {
            let screens = cx.new(|_| Screens::new(FixedModel(snapshot), IdleBackend));
            cx.new(|cx| Root::new(screens, window, cx))
        })
        .map_err(|source| PictureError::step(picture, "opening its window", source))?
        .into();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .map_err(|source| PictureError::step(picture, "drawing its frame", source))?;
    cx.run_until_parked();
    let image = cx
        .capture_screenshot(window)
        .map_err(|source| PictureError::step(picture, "capturing its image", source))?;
    if is_blank(image.as_raw()) {
        return Err(PictureError::Blank { picture: picture.to_owned() });
    }
    image
        .save(folder.join(format!("{picture}.png")))
        .map_err(|source| PictureError::step(picture, "saving its file", source))
}

/// An application of its own for one picture, in `theme`, so nothing carries over from the
/// picture before.
fn context(theme: ThemeMode) -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        current_platform(true).text_system(),
        Arc::new(Assets),
        current_headless_renderer,
    );
    cx.update(|cx| {
        gpui_kit::init(cx);
        // A picture shows the screen at rest, not part of the way through an animation.
        cx.set_reduce_motion(true);
        Theme::change(theme, None, cx);
    });
    cx
}

/// Whether every pixel has the same colour: nothing was drawn.
fn is_blank(bytes: &[u8]) -> bool {
    let (pixels, _) = bytes.as_chunks::<PIXEL_BYTES>();
    let mut pixels = pixels.iter();
    let first = pixels.next();
    pixels.all(|pixel| Some(pixel) == first)
}
