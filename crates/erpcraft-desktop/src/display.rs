// SPDX-License-Identifier: AGPL-3.0-only
//! Whether the environment names a display server, checked on Linux before the window opens.
//!
//! GPUI's Linux platform connects to the Wayland compositor `WAYLAND_DISPLAY` names, else the X
//! server `DISPLAY` names, a variable that is set but empty counting as unset. When neither
//! names one it starts headless and opens a window that draws nothing, so the program would run
//! with nothing on screen. The program refuses to start then. A variable naming a display server
//! that cannot be reached is GPUI's to report when it connects. GPUI also starts headless when
//! `ZED_HEADLESS` is set, whatever the display variables say; that is a deliberate request, so
//! it is not checked here.

use std::ffi::OsStr;

/// The environment names no display server.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("no display was found: neither WAYLAND_DISPLAY nor DISPLAY is set")]
pub(crate) struct NoDisplay;

/// Checks this process's `WAYLAND_DISPLAY` and `DISPLAY`.
///
/// # Errors
/// [`NoDisplay`] when neither names a display server.
#[cfg(target_os = "linux")]
pub(crate) fn display_from_environment() -> Result<(), NoDisplay> {
    let wayland = std::env::var_os("WAYLAND_DISPLAY");
    let x11 = std::env::var_os("DISPLAY");
    display(wayland.as_deref(), x11.as_deref())
}

/// Checks the values of `WAYLAND_DISPLAY` and `DISPLAY`.
///
/// # Errors
/// [`NoDisplay`] when neither is set to something other than an empty value.
pub(crate) fn display(wayland: Option<&OsStr>, x11: Option<&OsStr>) -> Result<(), NoDisplay> {
    let names_one = |value: Option<&OsStr>| value.is_some_and(|value| !value.is_empty());
    if names_one(wayland) || names_one(x11) { Ok(()) } else { Err(NoDisplay) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_variable_names_a_display() {
        let wayland = Some(OsStr::new("wayland-0"));
        let x11 = Some(OsStr::new(":0"));
        assert_eq!(display(wayland, None), Ok(()));
        assert_eq!(display(None, x11), Ok(()));
        assert_eq!(display(wayland, x11), Ok(()));
        // An empty one beside a set one: the set one is used.
        assert_eq!(display(Some(OsStr::new("")), x11), Ok(()));
    }

    #[test]
    fn neither_variable_set_or_both_empty_is_no_display() {
        assert_eq!(display(None, None), Err(NoDisplay));
        assert_eq!(display(Some(OsStr::new("")), None), Err(NoDisplay));
        assert_eq!(display(None, Some(OsStr::new(""))), Err(NoDisplay));
        assert_eq!(display(Some(OsStr::new("")), Some(OsStr::new(""))), Err(NoDisplay));
    }

    #[test]
    fn the_message_says_no_display_was_found() {
        assert_eq!(
            NoDisplay.to_string(),
            "no display was found: neither WAYLAND_DISPLAY nor DISPLAY is set"
        );
    }
}
