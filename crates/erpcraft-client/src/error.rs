// SPDX-License-Identifier: AGPL-3.0-only
//! [`ClientError`]: why a call failed, kept apart by who failed. The server's answer (an
//! [`ApiError`] with its HTTP status and request id, or the message of an error whose code this
//! build does not know), an answer that is not the API's envelope, the transport, and the
//! client's own refusals before anything is sent. A failed write carries the idempotency key it
//! was sent with, so the same change can be sent again later, and
//! [`ClientError::outcome_unknown`] says whether it may have been applied.

use std::sync::Arc;
use std::time::Duration;

use erpcraft_api::{ApiError, ErrorCode, FeedCursor};

use crate::key::IdempotencyKey;
use crate::session::Revocation;

/// Why a call failed.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The server answered with an error envelope.
    #[error("the server refused the request ({status}, {:?}): {}", error.code, error.message)]
    Api {
        /// The HTTP status.
        status: u16,
        /// The server's error: code, message and the fields at fault.
        error: ApiError,
        /// The request's id, which finds it in the server's log.
        request_id: Option<String>,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// The server (or something in front of it) failed without the API's envelope.
    #[error("the server answered {status} without an API error")]
    Http {
        /// The HTTP status.
        status: u16,
        /// The request id header, if the answer carried one.
        request_id: Option<String>,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// The server answered with an error envelope whose code this build does not know (a newer
    /// server's). Its message, status and request id are kept, but no [`ErrorCode`] is read
    /// from it: [`ClientError::code`] is `None`, so it never reads as `UNAUTHENTICATED` (nor as
    /// any other code), and what it says of a write goes by its status, as for
    /// [`ClientError::Http`].
    #[error("the server refused the request ({status}, {code}): {message}")]
    UnknownCode {
        /// The HTTP status.
        status: u16,
        /// The code as the server wrote it.
        code: String,
        /// What happened and what to do next, for people, as the server wrote it.
        message: String,
        /// The request's id, which finds it in the server's log.
        request_id: Option<String>,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// A successful answer that was not the envelope expected, or one without its data. After a
    /// write the change may well be committed: send it again with the same key to learn.
    #[error("the server's answer ({status}) could not be read")]
    Decode {
        /// The HTTP status.
        status: u16,
        /// Why it could not be read; `None` when the envelope had no `data`.
        #[source]
        source: Option<serde_json::Error>,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// The request never got an answer: no connection, a timeout, TLS. (A body cut short after
    /// its status arrived is [`ClientError::BodyUnread`].)
    /// Whether a write was applied is unknown: send it again with the same key.
    #[error("the request could not be sent or its answer not received")]
    Transport {
        /// What failed.
        #[source]
        source: reqwest::Error,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// An answer came, with this status, but its body could not be read: it was cut short or the
    /// try's timeout ran out while it was read, or it was held unread through the wait before a
    /// retry, the call's deadline passed during the wait, and by then the body was gone (the
    /// try's timeout ran out, or the server closed the connection) or did not arrive within a
    /// few seconds. The status tells what came of a write: a success status means it was
    /// applied, a server error leaves it unknown (send it again with the same key), any other
    /// status means it was refused ([`ClientError::outcome_unknown`]).
    #[error("the server answered {status}, but its body could not be read")]
    BodyUnread {
        /// The HTTP status of the answer.
        status: u16,
        /// The request id header, if the answer carried one.
        request_id: Option<String>,
        /// Why the body could not be read: a failure, or no body in time.
        #[source]
        source: UnreadCause,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// The answer's body is larger than the client accepts ([`crate::Client::with_max_body`]).
    #[error("the answer's body is larger than {limit} bytes")]
    BodyTooLarge {
        /// The HTTP status of the answer.
        status: u16,
        /// The limit, in bytes.
        limit: usize,
        /// The idempotency key the write was sent with; `None` for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// A typed record could not be written as JSON (nothing was sent), or a record the server
    /// gave back could not be read into its type (after a write, the change is committed).
    #[error("a record could not be converted to or from its type")]
    Convert {
        /// Why.
        #[source]
        source: serde_json::Error,
        /// The idempotency key of the write whose answer could not be read; `None` before
        /// sending and for a read.
        idempotency_key: Option<IdempotencyKey>,
    },
    /// A typed write would send a link whose id the client cannot tell: two typed reads of the
    /// record at the version the write states gave different ids for the same place and name
    /// (linked records exchanged names in between), so the body could come from either, and
    /// linking by the name could silently link to the other record. Nothing was sent. It holds
    /// while the client remembers that version: read the record again untyped and write that
    /// `Record`, which carries its own link ids, or write once the record has a new version.
    #[error("the link at {field} has no single id: the record's links changed while it was open")]
    AmbiguousLink {
        /// The link's place, as the server names fields at fault: `company` on the record,
        /// `lines[0].company` in a row.
        field: String,
    },
    /// A refresh whose answer was lost may have spent the session's refresh token, so it is not
    /// presented again (the server would take it for a stolen token and end the session). The
    /// access token stays in use until it expires; sign in again for a new session.
    #[error("the session's refresh token may have been spent; sign in again")]
    RefreshSpent,
    /// The base URL given to [`crate::Client::new`] is not an absolute `http` or `https` URL.
    #[error("{0:?} is not an absolute http or https URL")]
    InvalidBaseUrl(String),
    /// A plain `http` base URL to a host that is not this machine, given to
    /// [`crate::Client::new`]: tokens and keys would cross the network in clear.
    /// [`crate::Client::new_insecure_http`] takes it, for a network the caller trusts.
    #[error("{0:?} is plain http to another host; use https")]
    InsecureBaseUrl(String),
    /// A record type path or a record name that cannot be put in a URL path (empty, `.` or
    /// `..`, or a record type path with characters other than lower case letters, digits, `-`
    /// and `_`).
    #[error("{0:?} cannot be used in a URL path")]
    InvalidPath(String),
    /// An idempotency key that is not 1 to 128 bytes of visible ASCII.
    #[error("an idempotency key is 1 to 128 visible ASCII characters")]
    InvalidIdempotencyKey,
    /// The call needs credentials and the client has none, or needs a session and the client
    /// holds an API key: a refresh, or a call only a signed-in person may make (the two-factor
    /// calls). Nothing was sent.
    #[error("the client is not signed in")]
    NotSignedIn,
    /// A refresh got its new pair after a sign-in, a sign-out or an API key had replaced the
    /// session it refreshed; the pair was dropped and the newer credentials kept.
    #[error("the credentials changed while the session was being refreshed")]
    CredentialsChanged,
    /// A [`crate::BoundClient`]'s session was replaced by a sign-in, a sign-out or an API key
    /// since it was bound, so it signs and refreshes nothing more; nothing was sent. Bind again
    /// ([`crate::Client::bound`]) to work with the credentials the client holds now.
    #[error("the session this call was bound to has been replaced")]
    SessionChanged,
    /// Signing out happened locally, but the server did not end the session for certain (the
    /// request was not sent, not answered, or answered with a failure), so the session may still
    /// be live there: pass `revocation` to [`crate::Client::revoke`] to try again.
    #[error("signed out here, but the server may not have ended the session")]
    SignOutIncomplete {
        /// What [`crate::Client::revoke`] needs; its `Debug` shows no secret.
        revocation: Revocation,
        /// Why the server did not end it for certain.
        #[source]
        source: Box<ClientError>,
    },
    /// The system gave no random bytes for an idempotency key.
    #[error("no random bytes for an idempotency key")]
    Random(#[source] getrandom::Error),
    /// The change feed's server refused a subscription (`NOT_FOUND` for an unknown record type
    /// or a record the user may not read, `BAD_REQUEST` for a refused subscription) or the
    /// connection (`UNAUTHENTICATED` with an API key, or after a refresh did not help).
    #[error("the change feed refused ({:?}): {}", error.code, error.message)]
    FeedRefused {
        /// The server's error.
        error: ApiError,
        /// When the refusal ended a subscription that had a position, that position: pass it to
        /// [`crate::ChangeFeed::subscribe_after`] to watch again without missing anything (after
        /// `UNAVAILABLE` or `INTERNAL`, which may pass). `None` for a refusal of the connection
        /// or of a subscription the server never took.
        cursor: Option<FeedCursor>,
    },
    /// The change feed stopped for good, for the reason in `source`; every subscription it held
    /// ends with this error.
    #[error("the change feed stopped")]
    FeedClosed {
        /// Why it stopped; shared by the errors of all its subscriptions.
        #[source]
        source: Arc<ClientError>,
    },
    /// The change feed's driver ([`crate::FeedDriver::run`]) has stopped or was dropped, so it
    /// takes no new subscription.
    #[error("the change feed is not running")]
    FeedEnded,
    /// A subscription whose subscribe message would be `length` bytes, more than the `limit` the
    /// server reads (a record type path far longer than any real one); nothing was sent.
    #[error("a subscribe message of {length} bytes is over the server's limit of {limit}")]
    SubscriptionTooLarge {
        /// The message's length in bytes.
        length: usize,
        /// The server's limit in bytes.
        limit: usize,
    },
    /// A feed holds at most `limit` subscriptions ([`erpcraft_api::MAX_SUBSCRIPTIONS`]); drop
    /// one before adding another.
    #[error("a change feed holds at most {limit} subscriptions")]
    TooManySubscriptions {
        /// The most subscriptions one feed holds.
        limit: usize,
    },
    /// The call's last try failed as `last`, which alone would say the write was not applied
    /// (no connection, or any refusal: a status alone does not prove the server looked the key
    /// up), but an earlier try of the same call may have applied it (a server error, or no
    /// answer after sending). The outcome is unknown: send it again with the key
    /// ([`ClientError::idempotency_key`], `last`'s). The status, code, request id and key are
    /// `last`'s.
    #[error("an earlier try may have been applied; the last one failed")]
    EarlierTryMayHaveApplied {
        /// How the last try failed.
        #[source]
        last: Box<ClientError>,
    },
    /// The change feed's WebSocket failed: no connection, TLS, the upgrade refused, or a frame
    /// that is binary, over the size limit or not a message of the feed. The feed reconnects by
    /// itself; this reaches a subscription only inside [`ClientError::FeedClosed`].
    #[error("the change feed's connection failed")]
    FeedConnection {
        /// What failed.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync + 'static>,
    },
}

/// Why the body of an answer held through a wait ([`ClientError::BodyUnread`]) was not read.
#[derive(Debug, thiserror::Error)]
pub enum UnreadCause {
    /// Reading it failed.
    #[error("reading the body failed")]
    Failed(#[source] reqwest::Error),
    /// It did not arrive within this time.
    #[error("the body did not arrive within {0:?}")]
    TimedOut(Duration),
}

impl ClientError {
    /// The server's error code, when the server answered with one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Api { error, .. } | Self::FeedRefused { error, .. } => Some(error.code),
            Self::EarlierTryMayHaveApplied { last } => last.code(),
            _ => None,
        }
    }

    /// Where a subscription the change feed's server ended can be watched again from, with
    /// [`crate::ChangeFeed::subscribe_after`]; `None` for any other error.
    pub fn resume_cursor(&self) -> Option<&FeedCursor> {
        match self {
            Self::FeedRefused { cursor, .. } => cursor.as_ref(),
            _ => None,
        }
    }

    /// The HTTP status, when the server answered.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. }
            | Self::Http { status, .. }
            | Self::UnknownCode { status, .. }
            | Self::Decode { status, .. }
            | Self::BodyUnread { status, .. }
            | Self::BodyTooLarge { status, .. } => Some(*status),
            Self::EarlierTryMayHaveApplied { last } => last.status(),
            _ => None,
        }
    }

    /// The request's id, when the answer carried one.
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Api { request_id, .. }
            | Self::Http { request_id, .. }
            | Self::UnknownCode { request_id, .. }
            | Self::BodyUnread { request_id, .. } => request_id.as_deref(),
            Self::EarlierTryMayHaveApplied { last } => last.request_id(),
            _ => None,
        }
    }

    /// The idempotency key a failed write was sent with: give it to
    /// [`crate::Client::with_idempotency_key`] to send the same change again, which the server
    /// applies at most once while it keeps the key: the server's key lifetime, 24 hours by
    /// default and between one hour and seven days. After that the same key runs the change
    /// again, so the caller checks what the server holds before a retry later than the server's
    /// lifetime (later than an hour, when the lifetime is not known). The server keeps keys per
    /// tenant and user: send it again only signed in as the same user of the same tenant.
    pub fn idempotency_key(&self) -> Option<&IdempotencyKey> {
        match self {
            Self::Api { idempotency_key, .. }
            | Self::Http { idempotency_key, .. }
            | Self::UnknownCode { idempotency_key, .. }
            | Self::Transport { idempotency_key, .. }
            | Self::BodyUnread { idempotency_key, .. }
            | Self::BodyTooLarge { idempotency_key, .. }
            | Self::Decode { idempotency_key, .. }
            | Self::Convert { idempotency_key, .. } => idempotency_key.as_ref(),
            Self::EarlierTryMayHaveApplied { last } => last.idempotency_key(),
            _ => None,
        }
    }

    /// Whether the call may or may not have taken effect: true exactly when nothing tells
    /// either way, over all its tries (the transport's own retries included). That is when no
    /// answer came for a try that may have been sent ([`ClientError::Transport`] but for a
    /// failure before sending), when the only answer is a server error status (`5xx`, with or
    /// without the API's envelope, its body read or not), and when the last try alone would say
    /// "not applied" but an earlier try of a keyed write may have applied it
    /// ([`ClientError::EarlierTryMayHaveApplied`]). An answer with a success status means it was
    /// applied (a body that could not be read or converted then does not change that); a
    /// refusal with any other status (`4xx`, `412` included) means it was not, unless an
    /// earlier try leaves it open as above; and an error before anything was sent, or of the
    /// change feed, means nothing was done.
    ///
    /// When it is true for a write, send it again with its key ([`ClientError::idempotency_key`],
    /// which every such error of a record write carries): the server applies it at most once
    /// and gives back its answer. That holds only for the same tenant and user: the server
    /// keeps keys per tenant and user, so a key is not portable to another principal, and a
    /// caller that has since signed in as someone else must not send it again (it would be a
    /// new write there).
    ///
    /// It speaks for one call only. A caller that sends the write again in a new call (with
    /// [`Client::with_idempotency_key`](crate::Client::with_idempotency_key)) must itself keep
    /// that the first call's outcome is unknown: the new call starts with no memory of it, so
    /// a refusal of the new call (`false` here) says only that this call applied nothing, not
    /// that the first one did not. Only a success of a call under the same key resolves it.
    ///
    /// Sign-in, refresh and sign-out carry no key; for a refresh see
    /// [`ClientError::refresh_token_spent`].
    pub fn outcome_unknown(&self) -> bool {
        match self {
            Self::Api { status, .. }
            | Self::Http { status, .. }
            | Self::UnknownCode { status, .. }
            | Self::BodyUnread { status, .. }
            | Self::BodyTooLarge { status, .. } => is_server_error(*status),
            Self::Transport { source, .. } => !crate::transport::certainly_unsent(source),
            Self::SignOutIncomplete { source, .. } => source.outcome_unknown(),
            Self::EarlierTryMayHaveApplied { .. } => true,
            _ => false,
        }
    }

    /// This error, the last try's, wrapped in [`ClientError::EarlierTryMayHaveApplied`] when a
    /// try of the call may have applied the write (`uncertain`) and this error alone would not
    /// say so.
    pub(crate) fn after_uncertain_try(self, uncertain: bool) -> Self {
        if uncertain && !self.outcome_unknown() {
            Self::EarlierTryMayHaveApplied { last: Box::new(self) }
        } else {
            self
        }
    }

    /// Whether the server itself answered and refused the request (an API error with a client
    /// status other than `429`), so it certainly did not do it and will not on a retry. Every
    /// other failure (nothing sent, no answer, an answer lost or unread, the server failing or
    /// overloaded, an error code this build does not know) leaves it open.
    pub(crate) fn server_refused(&self) -> bool {
        const SERVER_ERRORS: u16 = 500;
        const TOO_MANY_REQUESTS: u16 = 429;
        match self {
            Self::Api { status, .. } => *status < SERVER_ERRORS && *status != TOO_MANY_REQUESTS,
            _ => false,
        }
    }
}

/// Whether `status` is a server error (`5xx`), after which a request may or may not have
/// taken effect.
fn is_server_error(status: u16) -> bool {
    const SERVER_ERRORS: std::ops::Range<u16> = 500..600;
    SERVER_ERRORS.contains(&status)
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod outcome_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_error_gives_its_code_status_request_id_and_key() {
        let key = IdempotencyKey::parse("k-1").unwrap();
        let error = ClientError::Api {
            status: 404,
            error: ApiError::new(ErrorCode::NotFound, "No such company."),
            request_id: Some("r1".to_owned()),
            idempotency_key: Some(key.clone()),
        };
        assert_eq!(error.code(), Some(ErrorCode::NotFound));
        assert_eq!(error.status(), Some(404));
        assert_eq!(error.request_id(), Some("r1"));
        assert_eq!(error.idempotency_key(), Some(&key));
        assert!(error.server_refused());
        assert_eq!(ClientError::NotSignedIn.status(), None);
    }

    #[test]
    fn only_a_server_answer_refusing_the_request_counts_as_refused() {
        let http = ClientError::Http { status: 502, request_id: None, idempotency_key: None };
        assert!(!http.server_refused());
        let unavailable = ClientError::Api {
            status: 503,
            error: ApiError::new(ErrorCode::Unavailable, "Try again."),
            request_id: None,
            idempotency_key: None,
        };
        assert!(!unavailable.server_refused());
        // Failing before anything was sent leaves the request undone too.
        let unsent = ClientError::InvalidPath(String::new());
        assert!(!unsent.server_refused());
    }

    #[test]
    fn a_write_whose_answer_could_not_be_read_keeps_its_key() {
        let key = IdempotencyKey::parse("k-2").unwrap();
        let idempotency_key = Some(key.clone());
        let undecoded = ClientError::Decode { status: 201, source: None, idempotency_key };
        assert_eq!(undecoded.idempotency_key(), Some(&key));
        let source = <serde_json::Error as serde::de::Error>::custom("not a company");
        let unconverted = ClientError::Convert { source, idempotency_key: Some(key.clone()) };
        assert_eq!(unconverted.idempotency_key(), Some(&key));
    }
}
