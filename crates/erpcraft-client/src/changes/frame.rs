// SPDX-License-Identifier: AGPL-3.0-only
//! Frames as messages: a text frame read as a [`ServerMessage`] (refused over the size limit),
//! a [`ClientMessage`] written as one, and why a frame or the socket failed. A failed frame
//! drops the connection and the feed reconnects; it reaches a subscription only when the feed
//! cannot reconnect.

use erpcraft_api::{ClientMessage, ServerMessage};

use crate::error::ClientError;

/// Why the feed's socket or a frame failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum FrameError {
    /// A binary frame: the feed speaks JSON text only.
    #[error("the server sent a binary frame; the change feed speaks JSON text")]
    Binary,
    /// A frame larger than the limit.
    #[error("a frame of {length} bytes is over the limit of {limit}")]
    TooLarge {
        /// The frame's length in bytes.
        length: usize,
        /// The limit in bytes.
        limit: usize,
    },
    /// A text frame that is not a message of the feed.
    #[error("a frame is not a message of the change feed")]
    Unreadable(#[source] serde_json::Error),
    /// The server closed the connection.
    #[error("the server closed the change feed's connection")]
    Closed,
    /// The browser reported a failure; it gives no reason a page may read.
    #[cfg(target_arch = "wasm32")]
    #[error("{0}")]
    Browser(&'static str),
}

/// `error` as the client's error for a failed connection.
pub(crate) fn connection(error: FrameError) -> ClientError {
    ClientError::FeedConnection { source: Box::new(error) }
}

/// The text frame `text` as a server message.
///
/// # Errors
/// [`ClientError::FeedConnection`] for a frame over `limit` bytes or not a server message.
pub(crate) fn read_frame(text: &str, limit: usize) -> Result<ServerMessage, ClientError> {
    if text.len() > limit {
        return Err(connection(FrameError::TooLarge { length: text.len(), limit }));
    }
    serde_json::from_str(text).map_err(|error| connection(FrameError::Unreadable(error)))
}

/// `message` as a text frame.
///
/// # Errors
/// [`ClientError::Convert`] if it cannot be written as JSON (the feed's messages always can).
pub(crate) fn write_frame(message: &ClientMessage) -> Result<String, ClientError> {
    serde_json::to_string(message)
        .map_err(|source| ClientError::Convert { source, idempotency_key: None })
}

#[cfg(test)]
mod tests {
    use erpcraft_api::FeedCursor;

    use super::*;

    #[test]
    fn a_text_frame_reads_as_a_server_message() {
        let frame = r#"{"type":"reset","subscription":4,"cursor":"9.1"}"#;
        let read = read_frame(frame, 1_024).unwrap();
        let cursor = FeedCursor("9.1".to_owned());
        assert_eq!(read, ServerMessage::Reset { subscription: 4, cursor });
    }

    #[test]
    fn a_frame_over_the_limit_is_refused_before_it_is_read() {
        let frame = r#"{"type":"ready"}"#;
        assert_eq!(frame.len(), 16);
        assert!(read_frame(frame, 16).is_ok());
        let ClientError::FeedConnection { source } = read_frame(frame, 15).unwrap_err() else {
            panic!("an oversized frame is a connection failure");
        };
        assert_eq!(source.to_string(), "a frame of 16 bytes is over the limit of 15");
    }

    #[test]
    fn a_frame_that_is_not_a_message_is_a_connection_failure() {
        for frame in ["not json", r#"{"type":"gossip"}"#, "[]"] {
            let refused = read_frame(frame, 1_024);
            assert!(matches!(refused, Err(ClientError::FeedConnection { .. })), "{frame}");
        }
    }

    #[test]
    fn a_client_message_is_written_as_tagged_json() {
        let written = write_frame(&ClientMessage::Unsubscribe { id: 3 }).unwrap();
        assert_eq!(written, r#"{"type":"unsubscribe","id":3}"#);
    }
}
