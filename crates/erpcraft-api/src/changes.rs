// SPDX-License-Identifier: AGPL-3.0-only
//! The messages of the change feed, the WebSocket at [`CHANGES_PATH`].
//!
//! Every message is one JSON text frame: an object whose `type` says which message it is. The
//! client speaks [`ClientMessage`], the server [`ServerMessage`]. The first message a client
//! sends is [`ClientMessage::Auth`]: a browser's WebSocket cannot set headers, and a token in
//! the address would end up in logs. An event says which record changed and which fields; the
//! client reads the record through the API.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ApiError;
use crate::feed_filter::FieldFilter;

/// The path of the change feed's WebSocket.
pub const CHANGES_PATH: &str = "/api/v1/changes";

/// The most subscriptions one connection may hold.
pub const MAX_SUBSCRIPTIONS: usize = 64;

/// A position in the change feed, as [`ServerMessage::Event`] and [`ServerMessage::Subscribed`]
/// give it. Opaque to the client: keep the last one seen for a subscription and send it back as
/// `after` to miss nothing after a reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FeedCursor(pub String);

/// What a subscription watches.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// Every record of one record type, named by its route path (`companies`).
    RecordType {
        /// The record type's route path, as in `/api/v1/<path>`.
        path: String,
    },
    /// One record, by its numeric id.
    Record {
        /// The record type's route path, as in `/api/v1/<path>`.
        path: String,
        /// The record's id.
        record_id: i64,
    },
    /// The records of one record type that match `filters` (all of them), as a list screen
    /// shows them. An event is sent for a record that matches after the change, and for one
    /// that no longer does, marked [`Change::left`]; see [`Change::left`] for what a screen does
    /// with each. No filters watch every record, as [`Target::RecordType`] does. A single
    /// record type has no list.
    List {
        /// The record type's route path, as in `/api/v1/<path>`.
        path: String,
        /// The conditions, at most [`crate::MAX_FILTERS`].
        #[serde(default)]
        filters: Vec<FieldFilter>,
    },
}

impl Target {
    /// The record type's route path the target names.
    pub fn path(&self) -> &str {
        match self {
            Self::RecordType { path } | Self::Record { path, .. } | Self::List { path, .. } => path,
        }
    }
}

/// What a client sends.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// Who the connection is: the first message, and again whenever the access token was
    /// refreshed. The same tenant and token a request would carry in `x-tenant` and
    /// `Authorization`, except that the tenant's name is written as it is, not percent-encoded.
    Auth {
        /// The tenant's name, as typed.
        tenant: String,
        /// The access token or API key.
        token: String,
    },
    /// Starts a subscription. Answered by [`ServerMessage::Subscribed`], or by
    /// [`ServerMessage::Error`] naming `id`.
    Subscribe {
        /// The client's own number for this subscription, unique on the connection.
        id: u32,
        /// What to watch.
        target: Target,
        /// Where to resume: events after this position are sent first. `None` starts from now:
        /// no change made after [`ServerMessage::Subscribed`] is missed, and one committed just
        /// before it may still be sent.
        after: Option<FeedCursor>,
    },
    /// Ends a subscription; unknown ids are ignored.
    Unsubscribe {
        /// The subscription's number.
        id: u32,
    },
}

impl fmt::Debug for ClientMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth { tenant, .. } => {
                formatter.debug_struct("Auth").field("tenant", tenant).finish_non_exhaustive()
            }
            Self::Subscribe { id, target, after } => formatter
                .debug_struct("Subscribe")
                .field("id", id)
                .field("target", target)
                .field("after", after)
                .finish(),
            Self::Unsubscribe { id } => {
                formatter.debug_struct("Unsubscribe").field("id", id).finish()
            }
        }
    }
}

/// What a server sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// The last [`ClientMessage::Auth`] was accepted.
    Ready,
    /// A subscription is live. `cursor` is the feed's position when it started (or the `after`
    /// it resumed from): the place to resume from if no event arrives before a reconnect.
    Subscribed {
        /// The subscription's number.
        id: u32,
        /// The position to resume from.
        cursor: FeedCursor,
    },
    /// A record a subscription watches changed, and the user may read it.
    Event {
        /// The subscription's number.
        subscription: u32,
        /// This event's position: keep it, and send it as `after` when subscribing again.
        cursor: FeedCursor,
        /// What changed.
        change: Change,
    },
    /// The subscription is too far behind to be caught up event by event (or its `after` is
    /// older than the feed keeps): read the records again through the API. The subscription
    /// stays live from `cursor` on.
    Reset {
        /// The subscription's number.
        subscription: u32,
        /// The position the subscription continues from.
        cursor: FeedCursor,
    },
    /// Something was refused. With a `subscription`, only that subscription is affected (and it
    /// is not live); without one, the connection: `UNAUTHENTICATED` means send
    /// [`ClientMessage::Auth`] again (the token expired), after which events resume with none
    /// missed.
    Error {
        /// The subscription the error is about, if one.
        subscription: Option<u32>,
        /// The error, as in an envelope.
        error: ApiError,
    },
}

/// One change to one record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// The record type's route path, as in `/api/v1/<path>`.
    pub path: String,
    /// The record's id.
    pub record_id: i64,
    /// What happened to it.
    pub operation: Operation,
    /// The names of the fields that changed (table fields by their own name), sorted. Empty for
    /// a create and a delete. Never a secret field's name.
    pub fields: Vec<String>,
    /// When, ISO 8601 in UTC (`2026-01-15T09:30:00Z`).
    pub at: String,
    /// For a [`Target::List`] subscription only: `true` when the record does not match the
    /// list's filters after this change, so a screen showing the list drops it (it may never
    /// have shown it: a change to a filtered field of a record outside the list is sent this way
    /// too). `false` when it matches: a screen adds it if it does not show it yet, and reads it
    /// again otherwise. A delete is always `false`: the record is gone, drop it. Left out of the
    /// JSON when `false`, so other subscriptions' events read as before.
    #[serde(default, skip_serializing_if = "is_false")]
    pub left: bool,
}

/// `true` for `false`: [`Change::left`] is written only when it is set.
fn is_false(value: &bool) -> bool {
    !*value
}

/// What happened to a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// It was created.
    Create,
    /// Some of its fields changed.
    Change,
    /// It was deleted.
    Delete,
    /// It was submitted.
    Submit,
    /// It was cancelled.
    Cancel,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ErrorCode;

    #[test]
    fn client_messages_are_tagged_objects() {
        let auth = ClientMessage::Auth { tenant: "acme".to_owned(), token: "t".to_owned() };
        assert_eq!(
            serde_json::to_value(&auth).unwrap(),
            json!({"type": "auth", "tenant": "acme", "token": "t"})
        );
        let subscribe: ClientMessage = serde_json::from_value(json!({
            "type": "subscribe",
            "id": 7,
            "target": {"kind": "record", "path": "companies", "record_id": 3},
            "after": "12.34"
        }))
        .unwrap();
        let target = Target::Record { path: "companies".to_owned(), record_id: 3 };
        let after = Some(FeedCursor("12.34".to_owned()));
        assert_eq!(subscribe, ClientMessage::Subscribe { id: 7, target, after });
        let from_now: ClientMessage = serde_json::from_value(json!({
            "type": "subscribe",
            "id": 1,
            "target": {"kind": "record_type", "path": "companies"}
        }))
        .unwrap();
        let target = Target::RecordType { path: "companies".to_owned() };
        assert_eq!(from_now, ClientMessage::Subscribe { id: 1, target, after: None });
    }

    #[test]
    fn a_list_target_carries_its_filters_and_reads_without_them() {
        let list: Target = serde_json::from_value(json!({
            "kind": "list",
            "path": "companies",
            "filters": [{"field": "country", "op": "eq", "value": "Spain"}]
        }))
        .unwrap();
        let filters = vec![FieldFilter::eq("country", "Spain")];
        assert_eq!(list, Target::List { path: "companies".to_owned(), filters });
        assert_eq!(list.path(), "companies");
        let bare: Target =
            serde_json::from_value(json!({"kind": "list", "path": "companies"})).unwrap();
        assert_eq!(bare, Target::List { path: "companies".to_owned(), filters: Vec::new() });
    }

    #[test]
    fn left_is_written_only_when_set_and_reads_as_false_when_absent() {
        let mut change = Change {
            path: "companies".to_owned(),
            record_id: 3,
            operation: Operation::Change,
            fields: vec!["country".to_owned()],
            at: "2026-12-11T10:00:00Z".to_owned(),
            left: false,
        };
        let value = serde_json::to_value(&change).unwrap();
        assert_eq!(value.get("left"), None);
        assert_eq!(serde_json::from_value::<Change>(value).unwrap(), change);
        change.left = true;
        assert_eq!(serde_json::to_value(&change).unwrap().get("left"), Some(&json!(true)));
    }

    #[test]
    fn debug_never_shows_the_token() {
        let auth = ClientMessage::Auth { tenant: "acme".to_owned(), token: "secret".to_owned() };
        let shown = format!("{auth:?}");
        assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
    }

    #[test]
    fn server_messages_are_tagged_objects() {
        assert_eq!(serde_json::to_value(ServerMessage::Ready).unwrap(), json!({"type": "ready"}));
        let event = ServerMessage::Event {
            subscription: 7,
            cursor: FeedCursor("12.35".to_owned()),
            change: Change {
                path: "companies".to_owned(),
                record_id: 3,
                operation: Operation::Change,
                fields: vec!["abbr".to_owned()],
                at: "2026-12-11T10:00:00Z".to_owned(),
                left: false,
            },
        };
        assert_eq!(
            serde_json::to_value(&event).unwrap(),
            json!({
                "type": "event",
                "subscription": 7,
                "cursor": "12.35",
                "change": {
                    "path": "companies",
                    "record_id": 3,
                    "operation": "change",
                    "fields": ["abbr"],
                    "at": "2026-12-11T10:00:00Z"
                }
            })
        );
        let error = ServerMessage::Error {
            subscription: None,
            error: ApiError::new(ErrorCode::Unauthenticated, "Sign in again."),
        };
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value.get("type"), Some(&json!("error")));
        assert_eq!(value.get("subscription"), Some(&json!(null)));
        assert_eq!(value.pointer("/error/code"), Some(&json!("UNAUTHENTICATED")));
    }
}
