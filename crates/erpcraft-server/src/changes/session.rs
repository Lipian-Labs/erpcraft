// SPDX-License-Identifier: AGPL-3.0-only
//! [`Session`]: one connection's state, and what it does with each message.
//!
//! - **Auth first.** Until a valid `auth` arrives the session is `Waiting`, and any other frame
//!   is refused with `UNAUTHENTICATED` and the connection closed. The tenant and token are
//!   checked by the same code as a bearer request (`auth::authenticate_token`). Success admits
//!   the connection against its principal's limit and answers `ready`.
//! - **Expiry.** The token is checked again before a subscription is accepted, before a
//!   catch-up, and before each event (live or replayed), once the last check is older than
//!   [`crate::FeedConfig::auth_recheck`]. A refused token lapses the session: one
//!   `UNAUTHENTICATED` error, then nothing until an `auth` for the same tenant and user, after
//!   which every subscription is caught up from its own cursor, so nothing is missed. An `auth`
//!   for anyone else is refused and the connection closed.

use std::collections::BTreeMap;
use std::fmt;

use erpcraft_api::{ClientMessage, ServerMessage};
use erpcraft_auth::Principal;
use tokio::time::Instant;

use super::cursor::Position;
use super::hub::{Admission, ChangeFeed};
use super::protocol::{
    Ending, Outbox, another_principal, connection_error, too_many_connections, unauthenticated,
};
use super::targets::Watch;
use crate::app::AppState;
use crate::auth::{Credentials, authenticate_token, is_refused_credential};
use crate::edge::RequestId;
use crate::respond::{ServerError, api_error};

/// What a handler returns: carry on, or end the connection this way.
pub(crate) type Step = Result<(), Ending>;

/// A token kept to check it again. Never shown: `Debug` hides it.
pub(super) struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Token(<redacted>)")
    }
}

/// Who a session speaks for, and with what.
#[derive(Debug)]
pub(super) struct Signed {
    /// The principal the token authenticated.
    pub(super) principal: Principal,
    tenant: String,
    token: Token,
    /// When the token was last found valid.
    checked_at: Instant,
}

impl Signed {
    fn credentials(&self) -> Credentials<'_> {
        Credentials { tenant: &self.tenant, token: &self.token.0 }
    }
}

/// Where a session stands with authentication.
#[derive(Debug)]
pub(super) enum Auth {
    /// No valid `auth` yet.
    Waiting,
    /// Signed in: events flow.
    Live(Signed),
    /// The token was refused after sign-in: no events until a new `auth` for the same user.
    Lapsed(Signed),
}

/// One subscription: what it watches and how far it has got.
#[derive(Debug, Clone)]
pub(super) struct Subscription {
    /// What it watches.
    pub(super) watch: Watch,
    /// The last position it has dealt with (sent, refused or not matching); events at or
    /// before it are never sent to it.
    pub(super) cursor: Position,
}

/// How a token check before an event came out.
pub(super) enum Freshness {
    /// Still valid: send.
    Valid,
    /// Refused: the session has lapsed (the client was told).
    Lapsed,
    /// The check failed (the database): the event can't be sent.
    Failed(ServerError),
}

/// One connection's state.
pub(crate) struct Session {
    pub(super) state: AppState,
    pub(super) feed: ChangeFeed,
    pub(super) request_id: RequestId,
    pub(super) outbox: Outbox,
    pub(super) auth: Auth,
    pub(super) subscriptions: BTreeMap<u32, Subscription>,
    /// Held for its `Drop`, which gives the principal's connection back.
    _admission: Option<Admission>,
}

impl Session {
    /// A session waiting for its `auth`.
    pub(crate) fn new(
        state: AppState,
        feed: ChangeFeed,
        (request_id, outbox): (RequestId, Outbox),
    ) -> Self {
        Self {
            state,
            feed,
            request_id,
            outbox,
            auth: Auth::Waiting,
            subscriptions: BTreeMap::new(),
            _admission: None,
        }
    }

    /// `true` until a valid `auth` arrives.
    pub(crate) fn is_waiting(&self) -> bool {
        matches!(self.auth, Auth::Waiting)
    }

    /// The principal of a live session.
    pub(super) fn live_principal(&self) -> Option<Principal> {
        match &self.auth {
            Auth::Live(signed) => Some(signed.principal),
            Auth::Waiting | Auth::Lapsed(_) => None,
        }
    }

    /// Queues `message`; a failure ends the connection.
    pub(super) fn send(&self, message: &ServerMessage) -> Step {
        self.outbox.send(message).map_err(|error| {
            if let super::protocol::NotQueued::Encode(cause) = &error {
                self.log_failure("a change-feed message could not be written", cause);
            }
            error.ending()
        })
    }

    /// Refuses the connection: `UNAUTHENTICATED`, then close.
    pub(crate) fn refuse(&self) -> Step {
        self.send(&connection_error(unauthenticated()))?;
        Err(Ending::Refused)
    }

    /// Handles one message from the client.
    pub(crate) async fn on_message(&mut self, message: ClientMessage) -> Step {
        match message {
            ClientMessage::Auth { tenant, token } => self.on_auth(tenant, Token(token)).await,
            _ if self.is_waiting() => self.refuse(),
            ClientMessage::Subscribe { id, target, after } => {
                self.on_subscribe(id, (target, after)).await
            }
            ClientMessage::Unsubscribe { id } => {
                self.subscriptions.remove(&id);
                Ok(())
            }
        }
    }

    async fn on_auth(&mut self, tenant: String, token: Token) -> Step {
        let credentials = Credentials { tenant: &tenant, token: &token.0 };
        let principal = match authenticate_token(&self.state, credentials).await {
            Ok(principal) => principal,
            Err(error) if is_refused_credential(&error) => {
                tracing::debug!(request_id = self.request_id.as_str(), "change-feed auth refused");
                return self.refuse();
            }
            Err(error) => {
                self.log_failure("change-feed auth failed", &error);
                self.send(&connection_error(api_error(&error)))?;
                return Err(Ending::Failed);
            }
        };
        let signed = Signed { principal, tenant, token, checked_at: Instant::now() };
        match std::mem::replace(&mut self.auth, Auth::Waiting) {
            Auth::Waiting => self.admit(signed),
            Auth::Live(old) | Auth::Lapsed(old) if old.principal != principal => {
                self.send(&connection_error(another_principal()))?;
                Err(Ending::Refused)
            }
            Auth::Live(_) => {
                self.auth = Auth::Live(signed);
                self.send(&ServerMessage::Ready)
            }
            Auth::Lapsed(_) => {
                self.auth = Auth::Live(signed);
                self.send(&ServerMessage::Ready)?;
                self.recover_all().await
            }
        }
    }

    /// Admits the first sign-in against the principal's connection limit.
    fn admit(&mut self, signed: Signed) -> Step {
        let limit = self.state.config().change_feed.connections_per_principal;
        let Some(admission) = self.feed.admit(signed.principal, limit) else {
            self.send(&connection_error(too_many_connections()))?;
            return Err(Ending::TooMany);
        };
        tracing::debug!(
            request_id = self.request_id.as_str(),
            tenant_id = signed.principal.tenant_id.0,
            user_id = signed.principal.user_id.0,
            "change-feed connection signed in"
        );
        self._admission = Some(admission);
        self.auth = Auth::Live(signed);
        self.send(&ServerMessage::Ready)
    }

    /// Checks the token again if its last check is older than the recheck interval.
    pub(super) async fn freshness(&mut self) -> Result<Freshness, Ending> {
        let recheck = self.state.config().change_feed.auth_recheck;
        let Auth::Live(signed) = &mut self.auth else { return Ok(Freshness::Lapsed) };
        if signed.checked_at.elapsed() < recheck {
            return Ok(Freshness::Valid);
        }
        match authenticate_token(&self.state, signed.credentials()).await {
            Ok(principal) if principal == signed.principal => {
                signed.checked_at = Instant::now();
                Ok(Freshness::Valid)
            }
            Ok(_) => self.lapse(),
            Err(error) if is_refused_credential(&error) => self.lapse(),
            Err(error) => Ok(Freshness::Failed(error)),
        }
    }

    /// Lapses a live session and tells the client, once.
    fn lapse(&mut self) -> Result<Freshness, Ending> {
        if let Auth::Live(signed) = std::mem::replace(&mut self.auth, Auth::Waiting) {
            self.auth = Auth::Lapsed(signed);
        }
        tracing::debug!(request_id = self.request_id.as_str(), "change-feed token lapsed");
        self.send(&connection_error(unauthenticated()))?;
        Ok(Freshness::Lapsed)
    }

    /// Logs a failure (not a refusal) once, with the request id and the whole cause.
    pub(super) fn log_failure(&self, what: &'static str, error: &dyn std::error::Error) {
        let mut cause = error.to_string();
        let mut source = error.source();
        while let Some(next) = source {
            cause.push_str(": ");
            cause.push_str(&next.to_string());
            source = next.source();
        }
        tracing::warn!(request_id = self.request_id.as_str(), cause = %cause, "{what}");
    }
}
