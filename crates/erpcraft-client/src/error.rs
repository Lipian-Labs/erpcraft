// SPDX-License-Identifier: AGPL-3.0-only
//! [`ClientError`]: why a call failed, kept apart by who failed. The server's answer (an
//! [`ApiError`] with its HTTP status and request id), an answer that is not the API's envelope,
//! the transport, and the client's own refusals before anything is sent. A failed write carries
//! the idempotency key it was sent with, so the same change can be sent again later.

use erpcraft_api::{ApiError, ErrorCode};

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
    /// A successful answer that was not the envelope expected, or one without its data.
    #[error("the server's answer ({status}) could not be read")]
    Decode {
        /// The HTTP status.
        status: u16,
        /// Why it could not be read; `None` when the envelope had no `data`.
        #[source]
        source: Option<serde_json::Error>,
    },
    /// The request never got an answer: no connection, a timeout, TLS, or a body cut short.
    /// Whether a write was applied is unknown: send it again with the same key.
    #[error("the request could not be sent or its answer not received")]
    Transport {
        /// What failed.
        #[source]
        source: reqwest::Error,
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
    /// A typed record could not be written as JSON, or a record read back into its type.
    #[error("a record could not be converted to or from its type")]
    Convert(#[source] serde_json::Error),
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
    /// The call needs credentials and the client has none (or no session to refresh).
    #[error("the client is not signed in")]
    NotSignedIn,
    /// A refresh got its new pair after a sign-in, a sign-out or an API key had replaced the
    /// session it refreshed; the pair was dropped and the newer credentials kept.
    #[error("the credentials changed while the session was being refreshed")]
    CredentialsChanged,
    /// Signing out happened locally, but the server was not reached or its answer was lost, so
    /// the session may still be live there: pass `revocation` to [`crate::Client::revoke`] to try
    /// again.
    #[error("signed out here, but the server may not have ended the session")]
    SignOutIncomplete {
        /// What [`crate::Client::revoke`] needs; its `Debug` shows no secret.
        revocation: Revocation,
        /// Why the server was not reached.
        #[source]
        source: Box<ClientError>,
    },
    /// The system gave no random bytes for an idempotency key.
    #[error("no random bytes for an idempotency key")]
    Random(#[source] getrandom::Error),
}

impl ClientError {
    /// The server's error code, when the server answered with one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Api { error, .. } => Some(error.code),
            _ => None,
        }
    }

    /// The HTTP status, when the server answered.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. }
            | Self::Http { status, .. }
            | Self::Decode { status, .. }
            | Self::BodyTooLarge { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The request's id, when the answer carried one.
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Api { request_id, .. } | Self::Http { request_id, .. } => request_id.as_deref(),
            _ => None,
        }
    }

    /// The idempotency key a failed write was sent with: give it to
    /// [`crate::Client::with_idempotency_key`] to send the same change again, which the server
    /// applies at most once.
    pub fn idempotency_key(&self) -> Option<&IdempotencyKey> {
        match self {
            Self::Api { idempotency_key, .. }
            | Self::Http { idempotency_key, .. }
            | Self::Transport { idempotency_key, .. }
            | Self::BodyTooLarge { idempotency_key, .. } => idempotency_key.as_ref(),
            _ => None,
        }
    }

    /// Whether the server may not have seen the request, or its answer was lost: no answer, an
    /// answer from something in front of it, or the server saying it failed or is overloaded.
    pub(crate) fn server_unreached(&self) -> bool {
        const SERVER_ERRORS: u16 = 500;
        const TOO_MANY_REQUESTS: u16 = 429;
        match self {
            Self::Transport { .. } | Self::Http { .. } | Self::BodyTooLarge { .. } => true,
            Self::Api { status, .. } => *status >= SERVER_ERRORS || *status == TOO_MANY_REQUESTS,
            _ => false,
        }
    }
}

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
        assert!(!error.server_unreached());
        assert_eq!(ClientError::NotSignedIn.status(), None);
    }

    #[test]
    fn only_lost_or_failed_answers_count_as_unreached() {
        let http = ClientError::Http { status: 502, request_id: None, idempotency_key: None };
        assert!(http.server_unreached());
        let unavailable = ClientError::Api {
            status: 503,
            error: ApiError::new(ErrorCode::Unavailable, "Try again."),
            request_id: None,
            idempotency_key: None,
        };
        assert!(unavailable.server_unreached());
        assert!(!ClientError::NotSignedIn.server_unreached());
    }
}
