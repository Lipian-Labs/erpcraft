// SPDX-License-Identifier: AGPL-3.0-only
//! The wire: reading a client's frame as an `erpcraft_api::ClientMessage`, writing
//! `ServerMessage`s into a connection's bounded outgoing queue ([`Outbox`]), and the errors a
//! client is told. Messages say what happened and what to do; none carries SQL, a path or a
//! token.

use axum::extract::ws::{CloseFrame, Message, close_code};
use erpcraft_api::{ApiError, ClientMessage, ErrorCode, ServerMessage};
use erpcraft_records::BadFilter;
use tokio::sync::mpsc;

use super::error::FeedError;

/// A frame read from the client, as far as the feed cares.
#[derive(Debug)]
pub(crate) enum Incoming {
    /// A message.
    Message(ClientMessage),
    /// A text frame that is not a message; the text says what to send instead.
    Malformed,
    /// A text frame over the size limit.
    TooLarge,
    /// A binary frame: the feed speaks text only.
    Binary,
    /// A ping or a pong (the library answers pings by itself): the client is alive.
    Alive,
    /// The client closed the connection.
    Closed,
}

/// Reads `message` as the feed's, with frames over `max_bytes` refused.
pub(crate) fn read_frame(message: Message, max_bytes: usize) -> Incoming {
    match message {
        Message::Text(text) if text.len() > max_bytes => Incoming::TooLarge,
        Message::Text(text) => match serde_json::from_str::<ClientMessage>(text.as_str()) {
            Ok(message) => Incoming::Message(message),
            Err(_) => Incoming::Malformed,
        },
        Message::Binary(_) => Incoming::Binary,
        Message::Ping(_) | Message::Pong(_) => Incoming::Alive,
        Message::Close(_) => Incoming::Closed,
    }
}

/// Why a connection ends, which says the close code and reason the client gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    /// The client closed it, or went away.
    ClientClosed,
    /// No valid `auth` message first, in time, or for the same user.
    Refused,
    /// The principal holds too many connections.
    TooMany,
    /// A frame over the size limit.
    TooLarge,
    /// A binary frame.
    Binary,
    /// A frame the WebSocket library could not read (bad framing, or over twice the limit).
    Broken,
    /// The client stopped answering pings.
    Silent,
    /// The client does not read what it is sent.
    SlowReader,
    /// The server is shutting down.
    Shutdown,
    /// The server failed.
    Failed,
}

impl Ending {
    /// The close frame for this ending, if one is still worth sending.
    pub(crate) fn close_frame(self) -> Option<CloseFrame> {
        let (code, reason) = match self {
            Self::ClientClosed => (close_code::NORMAL, ""),
            Self::Refused => (close_code::POLICY, "authentication refused"),
            Self::TooMany => (close_code::AGAIN, "too many connections"),
            Self::TooLarge => (close_code::SIZE, "frame too large"),
            Self::Binary => (close_code::UNSUPPORTED, "text frames only"),
            Self::Broken => (close_code::PROTOCOL, "the frame could not be read"),
            Self::Silent => (close_code::POLICY, "no answer to pings"),
            Self::SlowReader => return None,
            Self::Shutdown => (close_code::AWAY, "server shutting down"),
            Self::Failed => (close_code::ERROR, "server error"),
        };
        Some(CloseFrame { code, reason: reason.into() })
    }
}

/// A connection's outgoing queue, bounded: a client that lets it fill is closed, never
/// buffered without end.
#[derive(Debug, Clone)]
pub(crate) struct Outbox {
    queue: mpsc::Sender<Message>,
}

/// Why a message could not be queued.
#[derive(Debug)]
pub(crate) enum NotQueued {
    /// The queue is full: the client does not read.
    Full,
    /// The connection's writer has ended.
    Gone,
    /// The message could not be written as JSON.
    Encode(FeedError),
}

impl NotQueued {
    /// How the connection ends because of it.
    pub(crate) fn ending(&self) -> Ending {
        match self {
            Self::Full => Ending::SlowReader,
            Self::Gone => Ending::ClientClosed,
            Self::Encode(_) => Ending::Failed,
        }
    }
}

impl Outbox {
    /// A queue of `capacity` messages (at least one) and its receiving end, for the writer.
    pub(crate) fn new(capacity: usize) -> (Self, mpsc::Receiver<Message>) {
        let (queue, receiver) = mpsc::channel(capacity.max(1));
        (Self { queue }, receiver)
    }

    /// Queues `message` as a JSON text frame.
    ///
    /// # Errors
    /// [`NotQueued`].
    pub(crate) fn send(&self, message: &ServerMessage) -> Result<(), NotQueued> {
        let text = serde_json::to_string(message)
            .map_err(|source| NotQueued::Encode(FeedError::Encode(source)))?;
        self.frame(Message::text(text))
    }

    /// Queues a raw frame (a ping or the close frame).
    ///
    /// # Errors
    /// [`NotQueued::Full`] or [`NotQueued::Gone`].
    pub(crate) fn frame(&self, frame: Message) -> Result<(), NotQueued> {
        self.queue.try_send(frame).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => NotQueued::Full,
            mpsc::error::TrySendError::Closed(_) => NotQueued::Gone,
        })
    }
}

/// An error about the connection (no subscription).
pub(crate) fn connection_error(error: ApiError) -> ServerMessage {
    ServerMessage::Error { subscription: None, error }
}

/// An error about subscription `id`.
pub(crate) fn subscription_error(id: u32, error: ApiError) -> ServerMessage {
    ServerMessage::Error { subscription: Some(id), error }
}

/// No `auth` first, a refused token, or a token that lapsed.
pub(crate) fn unauthenticated() -> ApiError {
    ApiError::new(
        ErrorCode::Unauthenticated,
        "Send an auth message with the tenant and a valid access token or API key. If your \
         token expired, send one with a new token: events resume with none missed.",
    )
}

/// An `auth` message for another user or tenant than the connection's.
pub(crate) fn another_principal() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "This connection speaks for one user of one tenant. Open a new connection for another.",
    )
}

/// The principal holds every connection it may.
pub(crate) fn too_many_connections() -> ApiError {
    ApiError::new(
        ErrorCode::RateLimited,
        "You have too many change-feed connections open. Close one, then connect again.",
    )
}

/// A frame over the size limit.
pub(crate) fn frame_too_large() -> ApiError {
    ApiError::new(ErrorCode::PayloadTooLarge, "The message is larger than the feed accepts.")
}

/// A binary frame.
pub(crate) fn binary_frame() -> ApiError {
    ApiError::new(ErrorCode::BadRequest, "The change feed takes JSON text frames only.")
}

/// A text frame that is not a message.
pub(crate) fn malformed() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "The frame is not a message of the change feed: a JSON object whose type is auth, \
         subscribe or unsubscribe.",
    )
}

/// A subscription id already in use on the connection.
pub(crate) fn duplicate_subscription() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "This subscription id is in use on this connection. Choose another, or unsubscribe it.",
    )
}

/// One subscription more than the connection may hold.
pub(crate) fn too_many_subscriptions() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        format!(
            "A connection holds at most {} subscriptions. Unsubscribe one first.",
            erpcraft_api::MAX_SUBSCRIPTIONS
        ),
    )
}

/// An `after` that is not a cursor of this feed.
pub(crate) fn bad_cursor() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "The cursor is not one this feed gave. Subscribe without one and read the records again.",
    )
}

/// One record of a single record type.
pub(crate) fn single_record() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "A single record type has one record and no id: subscribe to the record type.",
    )
}

/// A list of a single record type.
pub(crate) fn single_list() -> ApiError {
    ApiError::new(
        ErrorCode::BadRequest,
        "A single record type has one record and no list: subscribe to the record type.",
    )
}

/// A list's filters refused.
pub(crate) fn bad_filter(bad: BadFilter) -> ApiError {
    ApiError::new(ErrorCode::BadRequest, bad.message())
}

/// The feed has no position yet (its database away since the server started).
pub(crate) fn not_ready() -> ApiError {
    ApiError::new(ErrorCode::Unavailable, "The change feed is not ready yet. Try again.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_read_as_messages_or_refused_by_kind() {
        let auth = Message::text(r#"{"type": "auth", "tenant": "acme", "token": "kat_x"}"#);
        assert!(matches!(read_frame(auth, 1024), Incoming::Message(ClientMessage::Auth { .. })));
        let unsubscribe = Message::text(r#"{"type": "unsubscribe", "id": 3}"#);
        assert!(matches!(
            read_frame(unsubscribe, 1024),
            Incoming::Message(ClientMessage::Unsubscribe { id: 3 })
        ));
        for text in ["", "{}", "[]", r#"{"type": "subscribe", "id": -1}"#, "not json"] {
            assert!(matches!(read_frame(Message::text(text), 1024), Incoming::Malformed), "{text}");
        }
        assert!(matches!(read_frame(Message::binary(vec![1, 2]), 1024), Incoming::Binary));
        assert!(matches!(read_frame(Message::Ping(Vec::new().into()), 1024), Incoming::Alive));
        assert!(matches!(read_frame(Message::Close(None), 1024), Incoming::Closed));
    }

    #[test]
    fn a_frame_over_the_limit_is_too_large_before_it_is_parsed() {
        let text = format!(r#"{{"type": "unsubscribe", "id": 1}}{}"#, " ".repeat(40));
        assert!(matches!(
            read_frame(Message::text(text.clone()), text.len()),
            Incoming::Message(_)
        ));
        let limit = text.len().checked_sub(1).unwrap();
        assert!(matches!(read_frame(Message::text(text), limit), Incoming::TooLarge));
    }

    #[test]
    fn a_full_queue_is_a_slow_reader_and_a_dropped_one_is_gone() {
        let (outbox, receiver) = Outbox::new(1);
        outbox.send(&ServerMessage::Ready).unwrap();
        let full = outbox.send(&ServerMessage::Ready).unwrap_err();
        assert_eq!(full.ending(), Ending::SlowReader);
        drop(receiver);
        assert_eq!(outbox.send(&ServerMessage::Ready).unwrap_err().ending(), Ending::ClientClosed);
    }

    #[test]
    fn every_ending_but_a_slow_reader_says_why_in_its_close_frame() {
        assert_eq!(Ending::SlowReader.close_frame(), None);
        assert_eq!(Ending::TooLarge.close_frame().unwrap().code, close_code::SIZE);
        assert_eq!(Ending::Shutdown.close_frame().unwrap().code, close_code::AWAY);
        assert_eq!(Ending::Refused.close_frame().unwrap().code, close_code::POLICY);
    }
}
