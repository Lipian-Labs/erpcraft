// SPDX-License-Identifier: AGPL-3.0-only
//! The WebSocket at `erpcraft_api::CHANGES_PATH`: the upgrade, then one task per connection.
//!
//! - The route has no bearer gate (a browser's WebSocket can't set headers): it sits behind the
//!   address gate, like the sign-in routes, and the first message authenticates.
//! - The connection's receiver of the reader's rows is taken first, before anything is read, so
//!   no row released after the connection opened is lost to it.
//! - One task reads the client's frames and the reader's rows and decides; a second writes the
//!   outgoing queue to the socket. The queue is bounded: a client that does not read is closed.
//! - Text frames only, each at most `FeedConfig::max_frame_bytes` (the library refuses
//!   anything over twice that outright). Pings from the client are answered by the library;
//!   the server pings every `FeedConfig::ping_interval` and closes a connection silent for two.
//! - On shutdown every connection is sent a close frame ("going away"), even one opened just as
//!   shutdown began (the signal is read as it stands, not only waited for), and even while a
//!   handler waits on the database: each handler is raced against the signal and dropped where
//!   it waits. That is safe because the session is dropped right after, and at every await a
//!   subscription's cursor names only what was already queued for the client.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use erpcraft_api::CHANGES_PATH;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::{Instant, MissedTickBehavior};

use super::protocol::{
    Ending, Incoming, Outbox, binary_frame, connection_error, frame_too_large, malformed,
    read_frame,
};
use super::row::FeedRow;
use super::session::{Session, Step};
use crate::app::AppState;
use crate::config::FeedConfig;
use crate::edge::RequestId;
use crate::respond::{ServerError, error_response};

/// How long the writer may take to send what is queued, the close frame last, once the
/// connection ends.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// The shortest ping interval used, whatever the configuration says.
const MIN_PING_INTERVAL: Duration = Duration::from_millis(100);

/// The change feed's route.
pub(crate) fn change_routes() -> Router<AppState> {
    Router::new().route(CHANGES_PATH, get(upgrade))
}

async fn upgrade(
    State(state): State<AppState>,
    request_id: RequestId,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(rejection) => {
            let message = "This route is the change feed: open it as a WebSocket.";
            return error_response(&ServerError::malformed(message, rejection), &request_id);
        }
    };
    let library_limit = state.config().change_feed.max_frame_bytes.saturating_mul(2);
    upgrade
        .max_message_size(library_limit)
        .max_frame_size(library_limit)
        .on_upgrade(move |socket| connection(state, request_id, socket))
}

/// What the connection's task listens to.
struct Channels {
    frames: SplitStream<WebSocket>,
    rows: broadcast::Receiver<Arc<FeedRow>>,
    shutdown: watch::Receiver<bool>,
}

/// One connection, from the upgrade to the close.
async fn connection(state: AppState, request_id: RequestId, mut socket: WebSocket) {
    let feed = state.feed().clone();
    let Some(open) = feed.open() else {
        let close = Message::Close(Ending::Shutdown.close_frame());
        if let Err(error) = socket.send(close).await {
            tracing::debug!(error = %error, "a connection opened during shutdown went away");
        }
        return;
    };
    let rows = feed.subscribe();
    let shutdown = feed.shutdown_signal();
    let config = state.config().change_feed.clone();
    let (sink, frames) = socket.split();
    let (outbox, queue) = Outbox::new(config.outgoing_queue);
    let mut writer = tokio::spawn(write_frames(sink, queue));
    tracing::debug!(request_id = request_id.as_str(), "change-feed connection opened");
    let mut session = Session::new(state, feed, (request_id.clone(), outbox.clone()));
    let ending = drive(&mut session, Channels { frames, rows, shutdown }, &config).await;
    drop(session);
    tracing::debug!(request_id = request_id.as_str(), ?ending, "change-feed connection ended");
    if let Some(frame) = ending.close_frame() {
        // Nothing more to do if it can't be queued: the writer is gone or stuck.
        if outbox.frame(Message::Close(Some(frame))).is_err() {
            tracing::debug!(request_id = request_id.as_str(), "no room for the close frame");
        }
    }
    drop(outbox);
    match tokio::time::timeout(CLOSE_GRACE, &mut writer).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "a change-feed writer failed"),
        Err(_elapsed) => writer.abort(),
    }
    drop(open);
}

/// Writes the queue to the socket until it is closed or the socket fails.
async fn write_frames(mut sink: SplitSink<WebSocket, Message>, mut queue: mpsc::Receiver<Message>) {
    while let Some(frame) = queue.recv().await {
        let closing = matches!(frame, Message::Close(_));
        if let Err(error) = sink.send(frame).await {
            tracing::debug!(error = %error, "a change-feed client went away");
            return;
        }
        if closing {
            break;
        }
    }
    if let Err(error) = sink.close().await {
        tracing::debug!(error = %error, "a change-feed socket did not close cleanly");
    }
}

/// Runs the session until the connection ends, and says why.
async fn drive(session: &mut Session, mut channels: Channels, config: &FeedConfig) -> Ending {
    let auth_timer = tokio::time::sleep(config.auth_timeout);
    tokio::pin!(auth_timer);
    let interval = config.ping_interval.max(MIN_PING_INTERVAL);
    let mut ping = tokio::time::interval(interval);
    ping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ping.reset();
    let mut last_heard = Instant::now();
    loop {
        let step = tokio::select! {
            () = shutdown_begun(&mut channels.shutdown) => Err(Ending::Shutdown),
            frame = channels.frames.next() => {
                last_heard = Instant::now();
                let handler = on_frame(session, frame, config.max_frame_bytes);
                until_shutdown(&mut channels.shutdown, handler).await
            }
            received = channels.rows.recv() => {
                until_shutdown(&mut channels.shutdown, session.on_received(received)).await
            }
            () = &mut auth_timer, if session.is_waiting() => session.refuse(),
            _ = ping.tick() => on_ping(session, last_heard.elapsed(), interval),
        };
        if let Err(ending) = step {
            return ending;
        }
    }
}

/// Resolves once shutdown has begun: at once if it already has, since a receiver made after
/// the signal counts it as seen and `changed` alone would wait for ever; also when the feed is
/// gone (its sender dropped), which ends the connection the same way.
async fn shutdown_begun(shutdown: &mut watch::Receiver<bool>) {
    if shutdown.wait_for(|stopping| *stopping).await.is_err() {
        tracing::trace!("the change feed is gone");
    }
}

/// Runs `handler` unless shutdown begins first, in which case it is dropped where it waits
/// (a query, a catch-up) and the connection ends.
async fn until_shutdown(
    shutdown: &mut watch::Receiver<bool>,
    handler: impl Future<Output = Step>,
) -> Step {
    tokio::select! {
        step = handler => step,
        () = shutdown_begun(shutdown) => Err(Ending::Shutdown),
    }
}

/// Handles one frame from the client, or its absence (the client went away).
async fn on_frame(
    session: &mut Session,
    frame: Option<Result<Message, axum::Error>>,
    max_bytes: usize,
) -> Step {
    let message = match frame {
        None => return Err(Ending::ClientClosed),
        Some(Err(error)) => {
            let request_id = session.request_id.as_str();
            tracing::debug!(request_id, error = %error, "a change-feed frame could not be read");
            return Err(Ending::Broken);
        }
        Some(Ok(message)) => message,
    };
    match read_frame(message, max_bytes) {
        Incoming::Message(message) => session.on_message(message).await,
        Incoming::Malformed if session.is_waiting() => session.refuse(),
        Incoming::Malformed => session.send(&connection_error(malformed())),
        Incoming::TooLarge => {
            session.send(&connection_error(frame_too_large()))?;
            Err(Ending::TooLarge)
        }
        Incoming::Binary => {
            session.send(&connection_error(binary_frame()))?;
            Err(Ending::Binary)
        }
        Incoming::Alive => Ok(()),
        Incoming::Closed => Err(Ending::ClientClosed),
    }
}

/// Pings the client, or ends a connection silent for two intervals.
fn on_ping(session: &Session, silence: Duration, interval: Duration) -> Step {
    if silence > interval.saturating_mul(2) {
        return Err(Ending::Silent);
    }
    session.outbox.frame(Message::Ping(Vec::new().into())).map_err(|error| error.ending())
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use super::*;

    /// Long enough for anything that is ready to finish; short for a test that would hang.
    const PROMPTLY: Duration = Duration::from_secs(2);

    #[tokio::test]
    async fn a_receiver_made_after_shutdown_began_sees_it_at_once() {
        let (stop, _first) = watch::channel(false);
        stop.send_replace(true);
        let mut late = stop.subscribe();
        let seen = tokio::time::timeout(PROMPTLY, shutdown_begun(&mut late)).await;
        assert!(seen.is_ok(), "a connection opened during shutdown would never close");
    }

    #[tokio::test]
    async fn shutdown_later_and_a_dropped_feed_are_seen_too() {
        let (stop, mut receiver) = watch::channel(false);
        let waiting = tokio::spawn(async move { shutdown_begun(&mut receiver).await });
        // Lets the task start waiting first.
        tokio::task::yield_now().await;
        stop.send_replace(true);
        assert!(tokio::time::timeout(PROMPTLY, waiting).await.is_ok());

        let (gone, mut receiver) = watch::channel(false);
        drop(gone);
        assert!(tokio::time::timeout(PROMPTLY, shutdown_begun(&mut receiver)).await.is_ok());
    }

    #[tokio::test]
    async fn a_handler_still_waiting_is_dropped_when_shutdown_begins() {
        let (stop, mut receiver) = watch::channel(false);
        let handler = pending::<Step>();
        let racing = tokio::spawn(async move { until_shutdown(&mut receiver, handler).await });
        stop.send_replace(true);
        let step = tokio::time::timeout(PROMPTLY, racing).await.unwrap().unwrap();
        assert!(matches!(step, Err(Ending::Shutdown)));
    }

    #[tokio::test]
    async fn a_handler_that_finishes_gives_its_own_step() {
        let (_stop, mut receiver) = watch::channel(false);
        let step = until_shutdown(&mut receiver, async { Err(Ending::Silent) }).await;
        assert!(matches!(step, Err(Ending::Silent)));
    }
}
