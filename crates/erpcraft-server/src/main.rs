// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-server`: reads its settings from the environment (see the crate's README), opens a
//! lazy connection pool, and serves the API until Ctrl-C or SIGTERM, finishing the requests in
//! flight. It never runs migrations: they are their own step (`docs/plan.md`, "Deployment and
//! high availability").

use std::net::SocketAddr;
use std::process::ExitCode;
use std::str::FromStr;

use erpcraft_server::{AppState, Settings, app, connect_lazy};
use sqlx::postgres::PgConnectOptions;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let settings = match Settings::from_env() {
        Ok(settings) => settings,
        Err(error) => {
            start_logging("info");
            tracing::error!(error = %error, "the settings could not be read");
            return ExitCode::FAILURE;
        }
    };
    start_logging(&settings.log_filter);
    match serve(settings).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error = %error, "the server stopped");
            ExitCode::FAILURE
        }
    }
}

/// Logs to standard output through `tracing`, filtered by `filter` (or `info` if it can't be
/// read).
fn start_logging(filter: &str) {
    let filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("info"));
    if let Err(error) = tracing_subscriber::fmt().with_env_filter(filter).try_init() {
        // Only possible when a subscriber is already set, which then takes this line.
        tracing::warn!(error = %error, "logging was already set up");
    }
}

/// Builds the app and serves it until a shutdown signal.
async fn serve(settings: Settings) -> Result<(), String> {
    // The URL's parse error is not shown: it could repeat the URL, password and all.
    let options = PgConnectOptions::from_str(&settings.database_url)
        .map_err(|_| "ERPCRAFT_DATABASE_URL is not a valid Postgres URL".to_owned())?;
    let pool = connect_lazy(options, &settings.pool);
    let state = AppState::new(pool, settings.config.clone()).map_err(|error| error.to_string())?;
    let listener = TcpListener::bind(settings.listen)
        .await
        .map_err(|error| format!("could not listen on {}: {error}", settings.listen))?;
    tracing::info!(listen = %settings.listen, "serving");
    axum::serve(listener, app(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|error| format!("serving failed: {error}"))
}

/// Resolves on Ctrl-C, or on SIGTERM where there is one. If a signal can't be watched, the
/// failure is logged and that signal is never awaited.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %error, "Ctrl-C can't be watched");
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        () = ctrl_c => {}
        () = terminate() => {}
    }
    tracing::info!("shutting down: finishing the requests in flight");
}

#[cfg(unix)]
async fn terminate() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut stream) => {
            stream.recv().await;
        }
        Err(error) => {
            tracing::error!(error = %error, "SIGTERM can't be watched");
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(not(unix))]
async fn terminate() {
    std::future::pending::<()>().await;
}
