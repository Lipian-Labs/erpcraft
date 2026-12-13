// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-desktop`: ERPCraft's screens in one desktop window, for Linux and Windows.
//!
//! `erpcraft-desktop <server URL>` (or `ERPCRAFT_SERVER_URL`) starts a tokio runtime for the
//! client, opens the window with the screens of `erpcraft-ui` drawn from a fresh
//! `erpcraft_ui_model::Shell`, and runs until the window is closed. The session lives in memory
//! only; nothing is written to disk.

mod address;
mod backend;
#[cfg(any(target_os = "linux", test))]
mod display;

use std::cell::Cell;
use std::io::Write as _;
use std::process::ExitCode;
use std::rc::Rc;

use erpcraft_client::{Client, ClientError};
use erpcraft_ui::Screens;
use erpcraft_ui_model::Shell;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, WindowBounds, WindowOptions, px, size};

use crate::address::{AddressError, server_url_from_environment};
use crate::backend::ClientBackend;

/// The window's width when it opens, in logical pixels.
const WINDOW_WIDTH: f32 = 1024.0;
/// The window's height when it opens, in logical pixels.
const WINDOW_HEIGHT: f32 = 720.0;

/// Why the program could not start.
#[derive(Debug, thiserror::Error)]
enum StartError {
    /// No usable server URL was given.
    #[error(transparent)]
    Address(#[from] AddressError),
    /// The tokio runtime could not be started.
    #[error("the runtime for network requests could not be started: {0}")]
    Runtime(#[source] std::io::Error),
    /// The client refused the URL, or could not be built.
    #[error("{0}")]
    Client(#[source] ClientError),
    /// On Linux, the environment names no display server (GPUI would start headless).
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    NoDisplay(#[from] display::NoDisplay),
    /// The window could not be opened (no display, no graphics device); the reason is GPUI's.
    #[error("the window could not be opened: {0}")]
    Window(String),
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut stderr = std::io::stderr().lock();
            // If standard error cannot be written either, the exit code still tells.
            let _unwritten = writeln!(stderr, "erpcraft-desktop: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Reads the server's URL, checks there is a display (Linux), starts the runtime and the
/// client, and runs the window until it is closed.
fn start() -> Result<(), StartError> {
    let url = server_url_from_environment()?;
    #[cfg(target_os = "linux")]
    display::display_from_environment()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(StartError::Runtime)?;
    let client = {
        // reqwest's client is built inside the runtime it will run on.
        let _entered = runtime.enter();
        Client::new(&url).map_err(StartError::Client)?
    };
    run_window(ClientBackend::new(client, runtime.handle().clone()))
}

/// Opens the application and its one window, and returns when the window is closed. If the
/// window cannot be opened the application quits at once and the reason comes back as an
/// error, carried out of `run` (which returns nothing) through a cell the start-up task fills.
fn run_window(backend: ClientBackend) -> Result<(), StartError> {
    let not_opened: Rc<Cell<Option<String>>> = Rc::default();
    let reason = Rc::clone(&not_opened);
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _closed| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = window_options(cx);
        let opening = gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|_| Screens::new(Shell::new(), backend))
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opening.await {
                reason.set(Some(format!("{error:#}")));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    match not_opened.take() {
        Some(reason) => Err(StartError::Window(reason)),
        None => Ok(()),
    }
}

/// A window of the opening size, centred on the main display.
fn window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..WindowOptions::default()
    }
}
