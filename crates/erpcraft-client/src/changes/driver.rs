// SPDX-License-Identifier: AGPL-3.0-only
//! [`FeedDriver`]: the future that runs a change feed. It connects, authenticates, hands the
//! caller's commands and the server's messages to the state machine (`machine.rs`), writes the
//! frames the machine queues and delivers its events to the subscriptions' buffers. When the
//! connection drops it waits the client's backoff and connects again; when the server asks for
//! credentials again it sends the current ones, refreshing the session first if they are the
//! ones it refused. It stops when the [`crate::ChangeFeed`] is dropped (closing the socket) or
//! for good on an error every subscription then ends with.
//!
//! The caller runs it, on whatever executor it has: the crate starts no runtime. Natively it
//! needs tokio's (for the socket and the timer), in a browser any `spawn_local`.
//!
//! Writing to the socket gives way to the feed being dropped and is bounded by the client's
//! timeout: a socket whose write stalled or was abandoned is never used again (the connection
//! is dropped and a new one made). When the feed stops for good, subscriptions it had not taken
//! yet end with the same error as the others.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};

use erpcraft_api::ClientMessage;
use futures_channel::oneshot;
use futures_util::FutureExt;

use super::auth::{FeedAuth, Origin};
use super::command::{Batch, Key};
use super::feed::{FeedEvent, FeedShared};
use super::frame::{FrameError, connection, read_frame, write_frame};
use super::limits::{ConnectSettings, frame_limit};
use super::machine::{AuthStep, Directive, Effects, Fatal, Machine};
use super::reconnect::reconnect_delay;
use super::session_end::{SessionEnd, is_permanent, until_closed, within};
use super::slot::Outlet;
use super::socket::{Socket, connect};
use crate::client::Client;
use crate::error::ClientError;
use crate::session::AutoRefresh;
use crate::transport::sleep;

/// The frames to send and the subscriptions' buffers: what the machine acts on.
#[derive(Debug, Default)]
struct Outbox {
    frames: Vec<ClientMessage>,
    outlets: BTreeMap<Key, Outlet>,
}

impl Effects for Outbox {
    fn send(&mut self, message: ClientMessage) {
        self.frames.push(message);
    }

    fn deliver(&mut self, key: Key, event: FeedEvent) -> bool {
        // A subscription with no buffer was dropped; its unsubscribe is on its way.
        self.outlets.get(&key).is_none_or(|outlet| outlet.deliver(event))
    }

    fn end(&mut self, key: Key, error: Option<ClientError>) {
        if let Some(outlet) = self.outlets.remove(&key) {
            outlet.end(error);
        }
    }
}

/// What woke the session.
enum Input {
    Closed,
    Commands(Batch),
    Frame(String),
    Failed(ClientError),
    Ended,
}

/// Runs one change feed; made with its [`crate::ChangeFeed`] by [`Client::changes`].
pub struct FeedDriver {
    client: Client,
    url: String,
    settings: ConnectSettings,
    machine: Machine,
    outbox: Outbox,
    shared: Arc<FeedShared>,
    closed: oneshot::Receiver<()>,
}

impl FeedDriver {
    /// The driver of a feed at `url` for `origin`'s credentials, taking the handles' requests
    /// and the close signal from `handles`.
    pub(crate) fn new(
        client: Client,
        (url, origin): (String, Origin),
        handles: (Arc<FeedShared>, oneshot::Receiver<()>),
    ) -> Self {
        let transport = client.transport();
        let settings = ConnectSettings {
            frame_limit: frame_limit(transport.max_body),
            timeout: transport.timeout,
        };
        let (shared, closed) = handles;
        let machine = Machine::new(origin);
        Self { client, url, settings, machine, outbox: Outbox::default(), shared, closed }
    }

    /// Runs the feed until its [`crate::ChangeFeed`] is dropped (`Ok`) or it stops for good.
    /// Spawn it on the caller's executor; its subscriptions get nothing until it runs.
    ///
    /// # Errors
    /// Why the feed stopped, which its subscriptions also end with:
    /// [`ClientError::CredentialsChanged`] after a sign-out or another sign-in, else
    /// [`ClientError::FeedClosed`] (the server refused the credentials and a refresh did not
    /// help, the upgrade was refused with a client status, or the connection dropped under
    /// [`crate::RetryPolicy::NONE`]).
    pub async fn run(mut self) -> Result<(), ClientError> {
        let mut attempt = 0_u32;
        loop {
            let opened = until_closed(&mut self.closed, connect(&self.url, self.settings)).await;
            let cause = match opened {
                None => return Ok(()),
                Some(Err(cause)) => cause,
                Some(Ok(mut socket)) => {
                    let end = self.session(&mut socket).await;
                    socket.close().await;
                    match end {
                        SessionEnd::Closed => return Ok(()),
                        SessionEnd::Fatal(error) => return Err(error),
                        SessionEnd::Dropped { cause, was_ready } => {
                            if was_ready {
                                attempt = 0;
                            }
                            cause
                        }
                    }
                }
            };
            self.machine.disconnected();
            self.outbox.frames.clear();
            let wait = reconnect_delay(&self.client.transport().policy, attempt);
            let Some(wait) = wait.filter(|_| !is_permanent(&cause)) else {
                return Err(self.stop(&Fatal::Error(Arc::new(cause))));
            };
            attempt = attempt.saturating_add(1);
            if until_closed(&mut self.closed, sleep(wait)).await.is_none() {
                return Ok(());
            }
        }
    }

    /// Talks to the server over `socket` until it drops, the feed closes or stops.
    async fn session(&mut self, socket: &mut Socket) -> SessionEnd {
        self.machine.connected();
        if let Some(end) = self.authenticate().await {
            return end;
        }
        let mut was_ready = false;
        loop {
            if let Some(end) = self.flush(socket, was_ready).await {
                return end;
            }
            let input = std::future::poll_fn(|context| self.poll_input(socket, context)).await;
            let directive = match input {
                Input::Closed => return SessionEnd::Closed,
                Input::Commands(batch) => {
                    self.on_commands(batch);
                    continue;
                }
                Input::Frame(text) => match self.on_frame(&text) {
                    Ok(directive) => directive,
                    Err(end) => return end,
                },
                Input::Failed(cause) => return SessionEnd::Dropped { cause, was_ready },
                Input::Ended => {
                    let cause = connection(FrameError::Closed);
                    return SessionEnd::Dropped { cause, was_ready };
                }
            };
            was_ready = was_ready || self.machine.is_ready();
            match directive {
                Directive::Continue => {}
                Directive::Authenticate => {
                    if let Some(end) = self.authenticate().await {
                        return end;
                    }
                }
                Directive::Reconnect(cause) => return SessionEnd::Dropped { cause, was_ready },
            }
        }
    }

    /// Queues the current credentials, refreshing the session first when the server refused
    /// these very ones (bound to their stamp, so a clone's new sign-in in between is never
    /// refreshed in their place); `Some` when the feed stops instead. A refresh is never
    /// cancelled, not even by closing the feed: a refresh dropped half-way may spend the
    /// session's token.
    async fn authenticate(&mut self) -> Option<SessionEnd> {
        loop {
            let current = self.client.session_state().with(|store| FeedAuth::current(store));
            match self.machine.authenticate(current, &mut self.outbox) {
                AuthStep::Sent => return None,
                AuthStep::Stop(fatal) => return Some(SessionEnd::Fatal(self.stop(&fatal))),
                AuthStep::Refresh(refused) => match self.client.refresh_for(refused).await {
                    Ok(AutoRefresh::Refreshed) => self.machine.refreshed(),
                    // A clone changed the credentials since they were refused: plan again with
                    // the current ones (a rotation is sent, another session closes the feed).
                    Ok(AutoRefresh::Superseded) => {}
                    Err(ClientError::CredentialsChanged | ClientError::NotSignedIn) => {
                        let fatal = Fatal::CredentialsChanged;
                        return Some(SessionEnd::Fatal(self.stop(&fatal)));
                    }
                    Err(error) => {
                        let fatal = Fatal::Error(Arc::new(error));
                        return Some(SessionEnd::Fatal(self.stop(&fatal)));
                    }
                },
            }
        }
    }

    /// One frame from the server: refused if the credentials became another session's (no
    /// event of one user reaches another's session), else handed to the machine.
    fn on_frame(&mut self, text: &str) -> Result<Directive, SessionEnd> {
        let stamp = self.client.session_state().with(|store| store.stamp());
        if !self.machine.owns(stamp) {
            return Err(SessionEnd::Fatal(self.stop(&Fatal::CredentialsChanged)));
        }
        let read = read_frame(text, self.settings.frame_limit)
            .map_err(|cause| SessionEnd::Dropped { cause, was_ready: self.machine.is_ready() })?;
        // A message of a type this client does not know (from a newer server) is ignored.
        let Some(message) = read else { return Ok(Directive::Continue) };
        Ok(self.machine.on_message(message, &mut self.outbox))
    }

    /// What the caller's handles asked: drops, then new subscriptions, then resumes. Drops go
    /// first so that a replacement for a dropped subscription never counts against the
    /// server's limit together with the one it replaces.
    fn on_commands(&mut self, batch: Batch) {
        for key in batch.dropped {
            self.machine.unsubscribe(key, &mut self.outbox);
            self.outbox.outlets.remove(&key);
        }
        for request in batch.subscribes {
            self.outbox.outlets.insert(request.key, request.outlet);
            self.machine.subscribe(request.key, (request.target, request.after), &mut self.outbox);
        }
        for key in batch.resumes {
            self.machine.resume(key, &mut self.outbox);
        }
    }

    /// Writes the queued frames, giving way to the feed being dropped and within the client's
    /// timeout; `Some` when the session ends instead (the socket is then not used again).
    async fn flush(&mut self, socket: &mut Socket, was_ready: bool) -> Option<SessionEnd> {
        let frames = std::mem::take(&mut self.outbox.frames);
        if frames.is_empty() {
            return None;
        }
        let writing = within(self.settings.timeout, write_all(socket, frames));
        match until_closed(&mut self.closed, writing).await {
            None => Some(SessionEnd::Closed),
            Some(None) => {
                let cause = connection(FrameError::WriteTimeout);
                Some(SessionEnd::Dropped { cause, was_ready })
            }
            Some(Some(Err(cause))) => Some(SessionEnd::Dropped { cause, was_ready }),
            Some(Some(Ok(()))) => None,
        }
    }

    /// The next thing to handle: the feed closed, a command, or the socket.
    fn poll_input(&mut self, socket: &mut Socket, context: &mut Context<'_>) -> Poll<Input> {
        if self.closed.poll_unpin(context).is_ready() {
            return Poll::Ready(Input::Closed);
        }
        if let Poll::Ready(batch) = self.shared.commands.poll_take(context) {
            return Poll::Ready(Input::Commands(batch));
        }
        socket.poll_next(context).map(|frame| match frame {
            Some(Ok(text)) => Input::Frame(text),
            Some(Err(cause)) => Input::Failed(cause),
            None => Input::Ended,
        })
    }

    /// Stops the feed: every subscription ends with `fatal`'s error, which is returned, those
    /// the driver had not taken yet included; no new one is taken.
    fn stop(&mut self, fatal: &Fatal) -> ClientError {
        self.machine.fail(fatal, &mut self.outbox);
        for outlet in self.shared.commands.close() {
            outlet.end(Some(fatal.error()));
        }
        fatal.error()
    }
}

impl Drop for FeedDriver {
    /// However the driver ends (the feed dropped, a fatal error, or the future dropped by its
    /// executor), the feed takes no new subscription and the waiting ones end.
    fn drop(&mut self) {
        drop(self.shared.commands.close());
    }
}

/// Writes `frames` in order.
///
/// # Errors
/// [`ClientError::FeedConnection`] when the socket failed.
async fn write_all(socket: &mut Socket, frames: Vec<ClientMessage>) -> Result<(), ClientError> {
    for message in frames {
        socket.send(write_frame(&message)?).await?;
    }
    Ok(())
}

impl fmt::Debug for FeedDriver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FeedDriver")
            .field("url", &self.url)
            .field("machine", &self.machine)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_driver_runs_on_a_multithreaded_executor() {
        fn assert_send<T: Send>(_: &T) {}
        let client = Client::new("https://erp.example").unwrap().with_api_key("acme", "k");
        let (_feed, driver) = client.changes().unwrap();
        assert_send(&driver.run());
    }

    #[test]
    fn a_fatal_error_reaches_subscriptions_the_driver_had_not_taken() {
        let client = Client::new("https://erp.example").unwrap().with_api_key("acme", "k");
        let (feed, mut driver) = client.changes().unwrap();
        let mut waiting = feed.subscribe_record_type("companies").unwrap();
        let error = driver.stop(&Fatal::Error(Arc::new(ClientError::NotSignedIn)));
        assert!(matches!(error, ClientError::FeedClosed { .. }));
        let live =
            std::pin::pin!(waiting.live()).poll(&mut Context::from_waker(std::task::Waker::noop()));
        let Poll::Ready(Err(ClientError::FeedClosed { source })) = live else {
            panic!("{live:?}");
        };
        assert!(matches!(*source, ClientError::NotSignedIn));
        let refused = feed.subscribe_record_type("companies");
        assert!(matches!(refused, Err(ClientError::FeedEnded)));
    }

    /// Applies what the feed's handles asked since the driver last looked.
    fn apply(driver: &mut FeedDriver) {
        let context = Context::from_waker(std::task::Waker::noop());
        if let Poll::Ready(batch) = driver.shared.commands.poll_take(&context) {
            driver.on_commands(batch);
        }
    }

    #[test]
    fn a_replacement_in_the_same_batch_is_sent_after_the_drop() {
        let client = Client::new("https://erp.example").unwrap().with_api_key("acme", "k");
        let (feed, mut driver) = client.changes().unwrap();
        driver.machine.connected();
        let current = driver.client.session_state().with(|store| FeedAuth::current(store));
        let step = driver.machine.authenticate(current, &mut driver.outbox);
        assert!(matches!(step, AuthStep::Sent));
        driver.machine.on_message(erpcraft_api::ServerMessage::Ready, &mut driver.outbox);
        let old = feed.subscribe_record_type("companies").unwrap();
        apply(&mut driver);
        driver.outbox.frames.clear();
        drop(old);
        let _replacement = feed.subscribe_record_type("companies").unwrap();
        apply(&mut driver);
        let frames = &driver.outbox.frames[..];
        assert!(
            matches!(frames, [ClientMessage::Unsubscribe { .. }, ClientMessage::Subscribe { .. }]),
            "{frames:?}"
        );
    }

    #[test]
    fn a_dropped_subscription_has_no_buffer_and_takes_any_event() {
        let mut outbox = Outbox::default();
        assert!(outbox.deliver(3, FeedEvent::Reset));
        outbox.end(3, None);
        assert!(outbox.frames.is_empty());
    }
}
