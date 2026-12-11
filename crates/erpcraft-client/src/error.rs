// SPDX-License-Identifier: AGPL-3.0-only
//! [`ClientError`]: why a call failed, kept apart by who failed. The server's answer (an
//! [`ApiError`] with its HTTP status and request id), an answer that is not the API's envelope,
//! the transport, and the client's own refusals before anything is sent.

use erpcraft_api::{ApiError, ErrorCode};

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
    },
    /// The server (or something in front of it) failed without the API's envelope.
    #[error("the server answered {status} without an API error")]
    Http {
        /// The HTTP status.
        status: u16,
        /// The request id header, if the answer carried one.
        request_id: Option<String>,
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
    #[error("the request could not be sent or its answer not received")]
    Transport(#[source] reqwest::Error),
    /// A typed record could not be written as JSON, or a record read back into its type.
    #[error("a record could not be converted to or from its type")]
    Convert(#[source] serde_json::Error),
    /// The base URL given to [`crate::Client::new`] is not an absolute `http` or `https` URL.
    #[error("{0:?} is not an absolute http or https URL")]
    InvalidBaseUrl(String),
    /// A record type path or a record name that cannot be put in a URL path (empty, `.` or
    /// `..`, or a record type path with characters other than lower case letters, digits, `-`
    /// and `_`).
    #[error("{0:?} cannot be used in a URL path")]
    InvalidPath(String),
    /// The call needs credentials and the client has none (or no session to refresh).
    #[error("the client is not signed in")]
    NotSignedIn,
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
            Self::Api { status, .. } | Self::Http { status, .. } | Self::Decode { status, .. } => {
                Some(*status)
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_api_error_gives_its_code_status_and_request_id() {
        let error = ClientError::Api {
            status: 404,
            error: ApiError::new(ErrorCode::NotFound, "No such company."),
            request_id: Some("r1".to_owned()),
        };
        assert_eq!(error.code(), Some(ErrorCode::NotFound));
        assert_eq!(error.status(), Some(404));
        assert_eq!(error.request_id(), Some("r1"));
        assert_eq!(ClientError::NotSignedIn.status(), None);
    }
}
