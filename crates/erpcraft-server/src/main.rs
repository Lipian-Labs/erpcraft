// SPDX-License-Identifier: AGPL-3.0-only
//! `erpcraft-server`: reads its settings from the environment (see the crate's README), opens a
//! lazy connection pool, and serves the API until Ctrl-C or SIGTERM, finishing the requests in
//! flight. It never runs migrations: they are their own step (`docs/plan.md`, "Deployment and
//! high availability").

use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use erpcraft_db::HOST_ADDRESS_VAR;
use erpcraft_server::{
    AppState, DatabaseUrlError, Settings, StartError, app, connect_lazy, database_options,
};
use sqlx::postgres::PgConnectOptions;
use thiserror::Error;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

/// How long the binary waits, after serving stopped, for change-feed connections to close.
const FEED_CLOSE_WAIT: Duration = Duration::from_secs(10);

/// Why the server could not start, or stopped serving.
#[derive(Debug, Error)]
enum ServeError {
    /// The database URL was refused: not a valid Postgres URL, or leaving this machine without
    /// naming its `sslmode`. Neither case keeps the URL or its parse error.
    #[error(transparent)]
    DatabaseUrl(DatabaseUrlError),
    /// The app could not be built.
    #[error("the app could not be built")]
    Start(#[source] StartError),
    /// The listen address could not be bound.
    #[error("could not listen on {address}")]
    Listen {
        /// The address asked for.
        address: SocketAddr,
        /// Why not.
        #[source]
        source: std::io::Error,
    },
    /// Serving failed after it started.
    #[error("serving failed")]
    Serve(#[source] std::io::Error),
}

#[tokio::main]
async fn main() -> ExitCode {
    let settings = match Settings::from_env().and_then(with_optional_env) {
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
            let error: &(dyn std::error::Error + 'static) = &error;
            tracing::error!(error, "the server stopped");
            ExitCode::FAILURE
        }
    }
}

/// `settings` with the variables of the change feed (`ERPCRAFT_FEED_*`), the clean-up job
/// (`ERPCRAFT_CLEANUP_*`), the trusted proxies, the attachments' store (`ERPCRAFT_FILES_*`,
/// `ERPCRAFT_S3_*`), the agents' endpoint (`ERPCRAFT_MCP`), signing in through a provider
/// (`ERPCRAFT_PUBLIC_URL`, `ERPCRAFT_SECRETS_DIR`) and the browser origins allowed
/// (`ERPCRAFT_CORS_ORIGINS`) read from the environment.
fn with_optional_env(mut settings: Settings) -> Result<Settings, erpcraft_server::SettingsError> {
    settings.config.change_feed.read_env(|name| std::env::var(name).ok())?;
    settings.config.cleanup.read_env(|name| std::env::var(name).ok())?;
    settings.config.trusted_proxies.read_env(|name| std::env::var(name).ok())?;
    settings.config.files.read_env(|name| std::env::var(name).ok())?;
    settings.config.mcp.read_env(|name| std::env::var(name).ok())?;
    settings.config.sign_in.read_env(|name| std::env::var(name).ok())?;
    settings.config.cors.read_env(|name| std::env::var(name).ok())?;
    Ok(settings)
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
async fn serve(settings: Settings) -> Result<(), ServeError> {
    let options = connect_options(&settings.database_url)?;
    let pool = connect_lazy(options, &settings.pool);
    let state = AppState::new(pool, settings.config.clone()).map_err(ServeError::Start)?;
    let address = settings.listen;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|source| ServeError::Listen { address, source })?;
    tracing::info!(listen = %address, "serving");
    let feed = state.clone();
    let shutdown = async move {
        shutdown_signal().await;
        feed.stop_change_feed();
        feed.stop_cleanup();
    };
    let served = axum::serve(
        listener,
        app(state.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(ServeError::Serve);
    state.stop_change_feed();
    state.stop_cleanup();
    if tokio::time::timeout(FEED_CLOSE_WAIT, state.change_feed_closed()).await.is_err() {
        tracing::warn!("change-feed connections were still open when the server stopped");
    }
    // No time limit on these two: a sweep cut off while it removes content gives up the
    // content's lock with the removal still running (erpcraft-files' README).
    state.stop_cleanup_and_wait().await;
    state.attachment_sweeps_settled().await;
    served
}

/// The connection options in `url`, refused when it leaves this machine without naming its
/// `sslmode` (`database_options`). `PGHOSTADDR` is read as sqlx reads it (`std::env::var`, so a
/// value that is not UTF-8 counts as unset there too). Neither the URL nor its parse error is
/// ever logged: either could repeat the password.
fn connect_options(url: &str) -> Result<PgConnectOptions, ServeError> {
    let inherited_address = std::env::var(HOST_ADDRESS_VAR).ok();
    database_options(url, inherited_address.as_deref()).map_err(ServeError::DatabaseUrl)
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

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn a_bad_database_url_is_refused_without_repeating_it() {
        let error = connect_options("postgres://ana:hunter2@db:not-a-port/erp").unwrap_err();
        assert!(matches!(error, ServeError::DatabaseUrl(DatabaseUrlError::Invalid)));
        assert!(error.source().is_none());
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }

    #[test]
    fn a_listen_failure_keeps_its_cause() {
        let source = std::io::Error::from(std::io::ErrorKind::AddrInUse);
        let address = SocketAddr::from(([127, 0, 0, 1], 8080));
        let error = ServeError::Listen { address, source };
        assert_eq!(error.to_string(), "could not listen on 127.0.0.1:8080");
        assert!(error.source().is_some());
    }
}
