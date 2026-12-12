// SPDX-License-Identifier: AGPL-3.0-only
//! The feed's state machine, with no socket and no runtime: given a connection, a server
//! message, a caller's command or a drop, it says what to send, what to deliver to which
//! subscription and whether to authenticate again or reconnect. The driver does the I/O.
//!
//! - **Numbers.** A subscription keeps its own [`Key`] for life; the number the server knows
//!   (the wire id) is fresh for every `Subscribe`, so a stale event of an earlier connection or
//!   of a paused subscription is recognised and dropped.
//! - **Cursors.** Each subscription keeps the last position delivered to its buffer (from
//!   `Subscribed`, `Event` and `Reset`). After a drop, or after a pause, it subscribes again with
//!   `after` set to it; the server sends what follows, in order. The machine never replays its
//!   own events, so none is seen twice.
//! - **Live.** The first `Subscribed` of a subscription is delivered as [`FeedEvent::Live`]:
//!   from then on no change is missed, so the caller reads the records after it. A later
//!   `Subscribed` (after a reconnect or a pause) resumes from a cursor and is not delivered.
//! - **Phases.** Disconnected, authenticating (until `Ready`), ready, closed. Subscriptions
//!   added before `Ready` are sent once it comes.

use std::collections::BTreeMap;
use std::sync::Arc;

use erpcraft_api::{ApiError, ClientMessage, ErrorCode, FeedCursor, ServerMessage, Target};

use super::auth::{FeedAuth, Origin, Plan, plan};
use super::command::Key;
use super::feed::FeedEvent;
use crate::credentials::Stamp;
use crate::error::ClientError;

/// What the machine does to the world: the driver's frames and subscription buffers, or a
/// test's record of them.
pub(crate) trait Effects {
    /// Queues `message` for the socket.
    fn send(&mut self, message: ClientMessage);
    /// Delivers `event` to subscription `key`; `false` when its buffer is full.
    fn deliver(&mut self, key: Key, event: FeedEvent) -> bool;
    /// Ends subscription `key`, with `error` as its last item if any.
    fn end(&mut self, key: Key, error: Option<ClientError>);
}

/// Why the feed stopped for good.
#[derive(Debug, Clone)]
pub(crate) enum Fatal {
    /// Signed out, or signed in as another session.
    CredentialsChanged,
    /// This error; shared by every subscription's error.
    Error(Arc<ClientError>),
}

impl Fatal {
    /// The error one subscription (or the driver) ends with.
    pub(crate) fn error(&self) -> ClientError {
        match self {
            Self::CredentialsChanged => ClientError::CredentialsChanged,
            Self::Error(source) => ClientError::FeedClosed { source: Arc::clone(source) },
        }
    }
}

/// What the driver does after a server message.
#[derive(Debug)]
pub(crate) enum Directive {
    /// Read on.
    Continue,
    /// The server asks for credentials again (`UNAUTHENTICATED`).
    Authenticate,
    /// Drop the connection and reconnect; the error is why, if the feed cannot reconnect.
    Reconnect(ClientError),
}

/// The step authenticating took.
#[derive(Debug)]
pub(crate) enum AuthStep {
    /// Credentials were queued for the socket.
    Sent,
    /// Refresh the session of the credentials stamped so (the ones refused), tell
    /// [`Machine::refreshed`] if it was refreshed, and authenticate again.
    Refresh(Stamp),
    /// Stop the feed: call [`Machine::fail`] with this.
    Stop(Fatal),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Disconnected,
    Authenticating,
    Ready,
    Closed,
}

#[derive(Debug)]
struct Sub {
    target: Target,
    cursor: Option<FeedCursor>,
    wire: Option<u32>,
    paused: bool,
    /// Whether [`FeedEvent::Live`] was delivered (once, at the first `Subscribed`).
    announced: bool,
}

/// The feed's state.
#[derive(Debug)]
pub(crate) struct Machine {
    origin: Origin,
    subs: BTreeMap<Key, Sub>,
    wire: BTreeMap<u32, Key>,
    next_wire: u32,
    phase: Phase,
    last_sent: Option<Stamp>,
    refreshed: bool,
    refusal: Option<ApiError>,
}

impl Machine {
    /// A disconnected feed belonging to `origin`, with no subscription.
    pub(crate) fn new(origin: Origin) -> Self {
        Self {
            origin,
            subs: BTreeMap::new(),
            wire: BTreeMap::new(),
            next_wire: 1,
            phase: Phase::Disconnected,
            last_sent: None,
            refreshed: false,
            refusal: None,
        }
    }

    /// Whether the server took the last credentials sent.
    pub(crate) fn is_ready(&self) -> bool {
        self.phase == Phase::Ready
    }

    /// Whether credentials stamped `stamp` are still the feed's.
    pub(crate) fn owns(&self, stamp: Stamp) -> bool {
        self.origin.owns(stamp)
    }

    /// A new connection is open: authenticate on it next.
    pub(crate) fn connected(&mut self) {
        if self.phase != Phase::Closed {
            self.phase = Phase::Authenticating;
            self.last_sent = None;
        }
    }

    /// Sends `current` credentials if they will do, or says to refresh or stop.
    pub(crate) fn authenticate(
        &mut self,
        current: Option<FeedAuth>,
        out: &mut impl Effects,
    ) -> AuthStep {
        match plan(&self.origin, (self.last_sent, self.refreshed), current) {
            Plan::Send(auth) => {
                self.phase = Phase::Authenticating;
                self.last_sent = Some(auth.stamp);
                let bearer = auth.bearer;
                out.send(ClientMessage::Auth { tenant: bearer.tenant, token: bearer.token });
                AuthStep::Sent
            }
            Plan::Refresh(refused) => AuthStep::Refresh(refused),
            Plan::Changed => AuthStep::Stop(Fatal::CredentialsChanged),
            Plan::Fail => {
                let error = self.refusal.take().unwrap_or_else(unauthenticated);
                let refused = ClientError::FeedRefused { error, cursor: None };
                AuthStep::Stop(Fatal::Error(Arc::new(refused)))
            }
        }
    }

    /// The session was refreshed for this authentication; a second refusal ends the feed.
    pub(crate) fn refreshed(&mut self) {
        self.refreshed = true;
    }

    /// Adds subscription `key` watching `target` from `after` (`None`: from now); sent now if
    /// ready, else once ready.
    pub(crate) fn subscribe(
        &mut self,
        key: Key,
        (target, after): (Target, Option<FeedCursor>),
        out: &mut impl Effects,
    ) {
        if self.phase == Phase::Closed {
            out.end(key, None);
            return;
        }
        let sub = Sub { target, cursor: after, wire: None, paused: false, announced: false };
        self.subs.insert(key, sub);
        if self.is_ready() {
            self.send_subscribe(key, out);
        }
    }

    /// Removes subscription `key` (dropped by the caller).
    pub(crate) fn unsubscribe(&mut self, key: Key, out: &mut impl Effects) {
        if let Some(wire) = self.subs.remove(&key).and_then(|sub| sub.wire) {
            self.wire.remove(&wire);
            out.send(ClientMessage::Unsubscribe { id: wire });
        }
    }

    /// Resumes subscription `key` after its reader emptied its buffer.
    pub(crate) fn resume(&mut self, key: Key, out: &mut impl Effects) {
        let Some(sub) = self.subs.get_mut(&key) else { return };
        if !sub.paused {
            return;
        }
        sub.paused = false;
        if self.is_ready() {
            self.send_subscribe(key, out);
        }
    }

    /// The connection dropped: nothing the server knew stays; every subscription is sent again
    /// after its cursor once the next connection is ready.
    pub(crate) fn disconnected(&mut self) {
        if self.phase != Phase::Closed {
            self.phase = Phase::Disconnected;
        }
        self.wire.clear();
        self.last_sent = None;
        for sub in self.subs.values_mut() {
            sub.wire = None;
        }
    }

    /// Stops the feed: every subscription ends with `fatal`'s error.
    pub(crate) fn fail(&mut self, fatal: &Fatal, out: &mut impl Effects) {
        self.phase = Phase::Closed;
        self.wire.clear();
        for key in std::mem::take(&mut self.subs).into_keys() {
            out.end(key, Some(fatal.error()));
        }
    }

    /// Handles one server message.
    pub(crate) fn on_message(
        &mut self,
        message: ServerMessage,
        out: &mut impl Effects,
    ) -> Directive {
        if self.phase == Phase::Closed {
            return Directive::Continue;
        }
        match message {
            ServerMessage::Ready => self.on_ready(out),
            ServerMessage::Subscribed { id, cursor } => self.on_subscribed(id, cursor, out),
            ServerMessage::Event { subscription, cursor, change } => {
                self.deliver((subscription, cursor), FeedEvent::Changed(change), out);
            }
            ServerMessage::Reset { subscription, cursor } => {
                self.deliver((subscription, cursor), FeedEvent::Reset, out);
            }
            ServerMessage::Error { subscription: Some(id), error } => {
                return self.on_subscription_error(id, error, out);
            }
            ServerMessage::Error { subscription: None, error } => {
                if error.code == ErrorCode::Unauthenticated {
                    self.refusal = Some(error);
                    return Directive::Authenticate;
                }
                return Directive::Reconnect(ClientError::FeedRefused { error, cursor: None });
            }
        }
        Directive::Continue
    }

    /// The server refused or ended wire subscription `wire`. `UNAUTHENTICATED` (the token lapsed
    /// before the subscribe reached it) keeps the subscription, with its cursor, to send again
    /// once the server takes the credentials; if the feed thought it was ready, it
    /// authenticates again. Any other refusal ends the subscription, handing the caller its last
    /// cursor so it can watch again from there.
    fn on_subscription_error(
        &mut self,
        wire: u32,
        error: ApiError,
        out: &mut impl Effects,
    ) -> Directive {
        let Some(key) = self.wire.remove(&wire) else { return Directive::Continue };
        if error.code != ErrorCode::Unauthenticated {
            let cursor = self.subs.remove(&key).and_then(|sub| sub.cursor);
            out.end(key, Some(ClientError::FeedRefused { error, cursor }));
            return Directive::Continue;
        }
        if let Some(sub) = self.subs.get_mut(&key) {
            sub.wire = None;
        }
        if !self.is_ready() {
            return Directive::Continue;
        }
        self.refusal = Some(error);
        Directive::Authenticate
    }

    /// The server took the credentials: send every subscription it does not have yet.
    fn on_ready(&mut self, out: &mut impl Effects) {
        self.phase = Phase::Ready;
        self.refreshed = false;
        self.refusal = None;
        let unsent: Vec<Key> = self
            .subs
            .iter()
            .filter(|(_, sub)| sub.wire.is_none() && !sub.paused)
            .map(|(key, _)| *key)
            .collect();
        for key in unsent {
            self.send_subscribe(key, out);
        }
    }

    /// The server took subscription `wire`, from `cursor`: keep the cursor, and the first time
    /// (not after a reconnect or a resume, which continue from a cursor) tell the reader it is
    /// live.
    fn on_subscribed(&mut self, wire: u32, cursor: FeedCursor, out: &mut impl Effects) {
        let Some(sub) = self.wire.get(&wire).and_then(|key| self.subs.get_mut(key)) else {
            return;
        };
        sub.cursor = Some(cursor.clone());
        if !sub.announced {
            self.deliver((wire, cursor), FeedEvent::Live, out);
        }
    }

    /// Delivers `event` of wire subscription `wire`, at `cursor`; pauses it if its buffer is
    /// full, keeping the cursor of the last event delivered.
    fn deliver(
        &mut self,
        (wire, cursor): (u32, FeedCursor),
        event: FeedEvent,
        out: &mut impl Effects,
    ) {
        let Some(&key) = self.wire.get(&wire) else { return };
        let Some(sub) = self.subs.get_mut(&key) else { return };
        let announces = event == FeedEvent::Live;
        if out.deliver(key, event) {
            sub.cursor = Some(cursor);
            sub.announced = sub.announced || announces;
            return;
        }
        sub.paused = true;
        sub.wire = None;
        self.wire.remove(&wire);
        out.send(ClientMessage::Unsubscribe { id: wire });
    }

    /// Sends a `Subscribe` for `key` under a fresh wire id, after its cursor.
    fn send_subscribe(&mut self, key: Key, out: &mut impl Effects) {
        let id = fresh_wire_id(&self.wire, &mut self.next_wire);
        let Some(sub) = self.subs.get_mut(&key) else { return };
        self.wire.insert(id, key);
        sub.wire = Some(id);
        let (target, after) = (sub.target.clone(), sub.cursor.clone());
        out.send(ClientMessage::Subscribe { id, target, after });
    }
}

/// A wire id not in use, from `next` on. At most [`erpcraft_api::MAX_SUBSCRIPTIONS`] are in
/// use, so the search ends within that many steps.
fn fresh_wire_id(in_use: &BTreeMap<u32, Key>, next: &mut u32) -> u32 {
    loop {
        let id = *next;
        *next = next.wrapping_add(1);
        if !in_use.contains_key(&id) {
            return id;
        }
    }
}

/// The refusal reported when the server's own was not kept.
fn unauthenticated() -> ApiError {
    ApiError::new(ErrorCode::Unauthenticated, "The change feed refused the credentials.")
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;
