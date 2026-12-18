// SPDX-License-Identifier: AGPL-3.0-only
//! Frames as messages: a text frame read as a [`ServerMessage`] (refused over the size limit),
//! a [`ClientMessage`] written as one, and why a frame or the socket failed. A failed frame
//! drops the connection and the feed reconnects; it reaches a subscription only when the feed
//! cannot reconnect.

use erpcraft_api::{ClientMessage, FeedCursor, ServerMessage, Target};

use super::limits::SERVER_FRAME_LIMIT;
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
    /// Writing to the socket took longer than the client's timeout.
    #[error("writing to the change feed's connection timed out")]
    WriteTimeout,
    /// The browser received more than the feed keeps waiting for the driver.
    #[cfg(target_arch = "wasm32")]
    #[error("the browser received more than {limit} bytes the driver had not read yet")]
    Overflow {
        /// The budget in bytes.
        limit: usize,
    },
    /// The browser reported a failure; it gives no reason a page may read.
    #[cfg(target_arch = "wasm32")]
    #[error("{0}")]
    Browser(&'static str),
}

/// `error` as the client's error for a failed connection.
pub(crate) fn connection(error: FrameError) -> ClientError {
    ClientError::FeedConnection { source: Box::new(error) }
}

/// The `type` of every [`ServerMessage`] this client knows. A frame of another type comes
/// from a newer server and is ignored.
const KNOWN_TYPES: [&str; 5] = ["ready", "subscribed", "event", "reset", "error"];

/// The text frame `text` as a server message; `None` for a message of a type this client does
/// not know (a JSON object whose `type` is a string not in [`KNOWN_TYPES`]), which a newer
/// server may send and an older client ignores.
///
/// # Errors
/// [`ClientError::FeedConnection`] for a frame over `limit` bytes, or one that is not JSON, not
/// an object, has no string `type`, or has a known `type` with the wrong shape.
pub(crate) fn read_frame(text: &str, limit: usize) -> Result<Option<ServerMessage>, ClientError> {
    if text.len() > limit {
        return Err(connection(FrameError::TooLarge { length: text.len(), limit }));
    }
    match serde_json::from_str(text) {
        Ok(message) => Ok(Some(message)),
        Err(_) if is_unknown_type(text) => Ok(None),
        Err(error) => Err(connection(FrameError::Unreadable(error))),
    }
}

/// Whether `text` is a JSON object whose `type` is a string this client does not know.
fn is_unknown_type(text: &str) -> bool {
    let Ok(serde_json::Value::Object(object)) = serde_json::from_str(text) else {
        return false;
    };
    match object.get("type") {
        Some(serde_json::Value::String(kind)) => !KNOWN_TYPES.contains(&kind.as_str()),
        _ => false,
    }
}

/// Refuses a subscription whose `Subscribe` frame (with the largest id it could have) would be
/// larger than the server reads, before anything is sent: the server would close the
/// connection, and every reconnect would send it again.
///
/// # Errors
/// [`ClientError::SubscriptionTooLarge`] above [`SERVER_FRAME_LIMIT`].
pub(crate) fn check_subscribe_fits(
    target: &Target,
    after: Option<&FeedCursor>,
) -> Result<(), ClientError> {
    let largest =
        ClientMessage::Subscribe { id: u32::MAX, target: target.clone(), after: after.cloned() };
    let length = write_frame(&largest)?.len();
    if length > SERVER_FRAME_LIMIT {
        return Err(ClientError::SubscriptionTooLarge { length, limit: SERVER_FRAME_LIMIT });
    }
    Ok(())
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
    use erpcraft_api::{ApiError, Change, ErrorCode, FeedCursor, Operation};

    use super::*;

    #[test]
    fn a_text_frame_reads_as_a_server_message() {
        let frame = r#"{"type":"reset","subscription":4,"cursor":"9.1"}"#;
        let read = read_frame(frame, 1_024).unwrap();
        let cursor = FeedCursor("9.1".to_owned());
        assert_eq!(read, Some(ServerMessage::Reset { subscription: 4, cursor }));
    }

    #[test]
    fn a_frame_over_the_limit_is_refused_before_it_is_read() {
        let frame = r#"{"type":"ready"}"#;
        assert_eq!(frame.len(), 16);
        assert_eq!(read_frame(frame, 16).unwrap(), Some(ServerMessage::Ready));
        let ClientError::FeedConnection { source } = read_frame(frame, 15).unwrap_err() else {
            panic!("an oversized frame is a connection failure");
        };
        assert_eq!(source.to_string(), "a frame of 16 bytes is over the limit of 15");
    }

    #[test]
    fn a_message_of_a_type_this_client_does_not_know_is_ignored() {
        for frame in [r#"{"type":"gossip"}"#, r#"{"type":"presence","users":[1,2]}"#] {
            assert_eq!(read_frame(frame, 1_024).unwrap(), None, "{frame}");
        }
    }

    #[test]
    fn a_frame_that_is_not_a_message_is_a_connection_failure() {
        let refused = [
            "not json",
            r#"{"type":"ready""#,
            "[]",
            r#""ready""#,
            r#"{"kind":"ready"}"#,
            r#"{"type":7}"#,
            r#"{"type":null}"#,
            // Known types with the wrong shape.
            r#"{"type":"event","subscription":"one"}"#,
            r#"{"type":"subscribed","id":1}"#,
        ];
        for frame in refused {
            let read = read_frame(frame, 1_024);
            assert!(matches!(read, Err(ClientError::FeedConnection { .. })), "{frame}");
        }
    }

    #[test]
    fn the_known_types_are_exactly_those_of_the_server_messages() {
        let cursor = || FeedCursor("1".to_owned());
        let change = Change {
            path: "companies".to_owned(),
            record_id: 1,
            operation: Operation::Create,
            fields: Vec::new(),
            at: "2026-12-11T10:00:00Z".to_owned(),
            left: false,
        };
        let messages = [
            ServerMessage::Ready,
            ServerMessage::Subscribed { id: 1, cursor: cursor() },
            ServerMessage::Event { subscription: 1, cursor: cursor(), change },
            ServerMessage::Reset { subscription: 1, cursor: cursor() },
            ServerMessage::Error {
                subscription: None,
                error: ApiError::new(ErrorCode::Unauthenticated, "Sign in again."),
            },
        ];
        let type_of = |message: &ServerMessage| {
            let value = serde_json::to_value(message).unwrap();
            value["type"].as_str().unwrap().to_owned()
        };
        let types: Vec<String> = messages.iter().map(type_of).collect();
        assert_eq!(types, KNOWN_TYPES);
    }

    #[test]
    fn a_subscription_fits_up_to_the_server_frame_limit_and_not_a_byte_more() {
        // `{"type":"subscribe","id":4294967295,"target":{"kind":"record_type","path":"` is 75
        // bytes and `"},"after":null}` 16, so a path of 16,293 bytes makes exactly 16,384.
        let target = |length: usize| Target::RecordType { path: "a".repeat(length) };
        assert!(check_subscribe_fits(&target(16_293), None).is_ok());
        let refused = check_subscribe_fits(&target(16_294), None);
        let Err(ClientError::SubscriptionTooLarge { length, limit }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!((length, limit), (16_385, 16_384));
        let cursor = FeedCursor("1".repeat(100));
        assert!(check_subscribe_fits(&target(16_200), Some(&cursor)).is_err());
    }

    #[test]
    fn a_client_message_is_written_as_tagged_json() {
        let written = write_frame(&ClientMessage::Unsubscribe { id: 3 }).unwrap();
        assert_eq!(written, r#"{"type":"unsubscribe","id":3}"#);
    }
}
