// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-desktop`: ERPCraft's screens in one desktop window, for Linux and Windows.
//!
//! `erpcraft-desktop <server URL>` (or `ERPCRAFT_SERVER_URL`) starts a tokio runtime for the
//! client, opens the window with the screens of `erpcraft-ui` drawn from a fresh
//! `erpcraft_ui_model::Shell`, and runs until the window is closed. The session lives in memory
//! only; nothing is written to disk.

mod address;
mod backend;

use std::io::Write as _;
use std::process::ExitCode;

use erpcraft_client::{Client, ClientError};
use erpcraft_ui::Screens;
use erpcraft_ui_model::Shell;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, WindowBounds, WindowOptions, px, size};

use crate::address::{AddressError, SERVER_URL_VARIABLE, server_url};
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

/// Reads the server's URL, starts the runtime and the client, and runs the window until it is
/// closed.
fn start() -> Result<(), StartError> {
    let url = server_url(std::env::args().nth(1), std::env::var(SERVER_URL_VARIABLE).ok())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(StartError::Runtime)?;
    let client = {
        // reqwest's client is built inside the runtime it will run on.
        let _entered = runtime.enter();
        Client::new(&url).map_err(StartError::Client)?
    };
    run_window(ClientBackend::new(client, runtime.handle().clone()));
    Ok(())
}

/// Opens the application and its one window, and returns when the window is closed.
fn run_window(backend: ClientBackend) {
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx: &mut App| {
        gpui_kit::init(cx);
        cx.on_window_closed(|cx, _closed| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = window_options(cx);
        gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|_| Screens::new(Shell::new(), backend))
        })
        .detach_and_log_err(cx);
    });
}

/// A window of the opening size, centred on the main display.
fn window_options(cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..WindowOptions::default()
    }
}
