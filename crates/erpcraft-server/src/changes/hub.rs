// SPDX-License-Identifier: AGPL-3.0-only
//! [`ChangeFeed`]: the one feed of a server process, held by the app state. It starts the
//! reader (`super::reader`), hands each connection a receiver of the rows the reader releases
//! and the feed's current position, counts each principal's connections, and stops everything
//! on shutdown.
//!
//! The reader publishes a row's position before it sends the row. A connection takes its
//! receiver before it reads the position, so every row the receiver missed is at or before
//! that position: a subscription that starts from the position misses nothing after it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use erpcraft_auth::Principal;
use erpcraft_meta::Schema;
use sqlx::postgres::PgPool;
use tokio::sync::{broadcast, mpsc, watch};

use super::cursor::Position;
use super::reader::{Reader, run};
use super::row::FeedRow;
use super::targets::FeedRoutes;
use crate::app::StartError;
use crate::config::FeedConfig;

/// The most rows the reader keeps for slow connections, whatever the configuration says
/// (Tokio's channel refuses a capacity of zero or one beyond half the address space).
const MAX_BROADCAST_CAPACITY: usize = 65_536;

/// A principal as a map key: tenant and user ids.
type PrincipalKey = (i64, i64);

/// The feed of one server process; cheap to clone.
#[derive(Clone)]
pub(crate) struct ChangeFeed {
    inner: Arc<Inner>,
}

struct Inner {
    events: broadcast::Sender<Arc<FeedRow>>,
    position: watch::Receiver<Option<Position>>,
    shutdown: watch::Sender<bool>,
    connections: Arc<Mutex<HashMap<PrincipalKey, u32>>>,
    routes: FeedRoutes,
    /// Each open connection holds a clone; dropped on shutdown, so `closed` can wait for the
    /// last connection to end.
    open: Mutex<Option<mpsc::Sender<()>>>,
    all_closed: tokio::sync::Mutex<mpsc::Receiver<()>>,
}

/// One admitted connection of a principal; the count goes down when it is dropped.
pub(crate) struct Admission {
    key: PrincipalKey,
    connections: Arc<Mutex<HashMap<PrincipalKey, u32>>>,
}

/// An open connection's hold on the feed: shutdown waits until every one is dropped.
pub(crate) struct OpenConnection {
    _open: mpsc::Sender<()>,
}

impl ChangeFeed {
    /// The feed over `pool` for `schema`'s record types, with its reader started on the
    /// current Tokio runtime.
    ///
    /// # Errors
    /// [`StartError::NoRuntime`] outside a Tokio runtime, or the route errors of
    /// [`FeedRoutes::build`].
    pub(crate) fn start(
        pool: PgPool,
        schema: &Schema,
        config: &FeedConfig,
    ) -> Result<Self, StartError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(StartError::NoRuntime)?;
        let routes = FeedRoutes::build(schema)?;
        let capacity = config.broadcast_capacity.clamp(1, MAX_BROADCAST_CAPACITY);
        let (events, _) = broadcast::channel(capacity);
        let (position_tx, position) = watch::channel(None);
        let (shutdown, stop) = watch::channel(false);
        let (open, all_closed) = mpsc::channel(1);
        let reader = Reader::new(pool, (events.clone(), position_tx), (stop, config));
        // Detached: the reader ends by itself on shutdown, when the feed is dropped, or when
        // the pool is closed.
        drop(runtime.spawn(run(reader)));
        let inner = Inner {
            events,
            position,
            shutdown,
            connections: Arc::default(),
            routes,
            open: Mutex::new(Some(open)),
            all_closed: tokio::sync::Mutex::new(all_closed),
        };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// A receiver of every row released from now on. Take it before reading the position.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<Arc<FeedRow>> {
        self.inner.events.subscribe()
    }

    /// The feed's current position, waiting up to `timeout` while the reader has not read it
    /// yet (the database away at start); `None` if it still has not.
    pub(crate) async fn position(&self, timeout: Duration) -> Option<Position> {
        let mut receiver = self.inner.position.clone();
        let known = tokio::time::timeout(timeout, receiver.wait_for(Option::is_some)).await;
        match known {
            Ok(Ok(position)) => *position,
            // The reader ended before it read a position, or it is still trying.
            Ok(Err(_)) | Err(_) => None,
        }
    }

    /// The route paths and record types the feed knows.
    pub(crate) fn routes(&self) -> &FeedRoutes {
        &self.inner.routes
    }

    /// A receiver that turns `true` on shutdown.
    pub(crate) fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.inner.shutdown.subscribe()
    }

    /// A hold for a new connection, or `None` once shutdown has begun.
    pub(crate) fn open(&self) -> Option<OpenConnection> {
        let open = self.inner.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.as_ref().map(|sender| OpenConnection { _open: sender.clone() })
    }

    /// Admits one more connection for `principal`, or `None` when it already holds `limit`.
    pub(crate) fn admit(&self, principal: Principal, limit: u32) -> Option<Admission> {
        let key = (principal.tenant_id.0, principal.user_id.0);
        let mut counts = self.inner.connections.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(key).or_insert(0);
        if *count >= limit {
            return None;
        }
        *count = count.checked_add(1)?;
        Some(Admission { key, connections: Arc::clone(&self.inner.connections) })
    }

    /// Stops the reader and tells every connection to close.
    pub(crate) fn stop(&self) {
        self.inner.shutdown.send_replace(true);
        self.inner.open.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    /// Resolves once [`ChangeFeed::stop`] was called and every connection has ended.
    pub(crate) async fn closed(&self) {
        let mut all_closed = self.inner.all_closed.lock().await;
        // `recv` gives `None` only when every sender is gone: the feed's own (dropped by
        // `stop`) and every open connection's.
        while all_closed.recv().await.is_some() {}
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        let mut counts = self.connections.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = counts.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                counts.remove(&self.key);
            }
        }
    }
}
