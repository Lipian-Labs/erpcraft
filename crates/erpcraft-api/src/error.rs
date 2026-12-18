// SPDX-License-Identifier: AGPL-3.0-only
//! Errors as they travel: a code for programs, a message for people, and the fields at fault.

use serde::{Deserialize, Serialize};

/// Why a request failed. The message is safe to show: it never carries SQL, paths or a trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// What kind of failure, for programs.
    pub code: ErrorCode,
    /// What happened and what to do next, for people.
    pub message: String,
    /// The fields at fault, for a body that was understood but refused. Empty otherwise.
    #[serde(default)]
    pub details: Vec<ErrorDetail>,
}

impl ApiError {
    /// An error with no field details.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), details: Vec::new() }
    }

    /// The same error, naming the fields at fault.
    #[must_use]
    pub fn with_details(mut self, details: Vec<ErrorDetail>) -> Self {
        self.details = details;
        self
    }
}

/// One field of the request and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDetail {
    /// The field, as named in the body; a field of a child row is `table[index].field`.
    pub field: String,
    /// What is wrong with it.
    pub issue: String,
}

/// The kinds of failure. Each has one HTTP status ([`ErrorCode::status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    /// The request could not be read: malformed JSON, a bad path, query, cursor or header.
    BadRequest,
    /// A write came without its idempotency key.
    IdempotencyKeyRequired,
    /// No credentials, or credentials that are wrong, expired or revoked.
    Unauthenticated,
    /// Signed in, but not allowed to do this.
    Forbidden,
    /// No such route or record (or none the caller may know of).
    NotFound,
    /// The route exists but not with this method.
    MethodNotAllowed,
    /// The change collides with what is stored: a name already taken, a record still linked to.
    Conflict,
    /// The write stated the version it expected (`If-Match`) and the record has another one:
    /// it changed since it was read. Nothing was changed; read it again.
    PreconditionFailed,
    /// The body is larger than the server accepts.
    PayloadTooLarge,
    /// The body was read but its values are refused; `details` names the fields.
    ValidationFailed,
    /// The idempotency key was used before for a different request.
    IdempotencyKeyReused,
    /// Too many requests; the `Retry-After` header says when to try again.
    RateLimited,
    /// The server failed. The request id finds the cause in its log.
    Internal,
    /// The server cannot reach what it needs right now (the database); try again.
    Unavailable,
    /// This server has no file store configured, so attachments can't be uploaded, listed or
    /// downloaded; an administrator must set one.
    AttachmentsNotConfigured,
    /// The password was right, but the person has two-factor sign-in on and the request carried
    /// no code: ask for the code from their authenticator app (or a recovery code) and send the
    /// whole request again with it.
    SecondFactorRequired,
    /// The code from the authenticator app, or the recovery code, was wrong, already used or too
    /// old. Nothing was changed; ask for a new code.
    SecondFactorInvalid,
    /// Signed in, but the person's organisation requires two-factor sign-in and theirs is off:
    /// until they turn it on (the two-factor routes still answer), nothing else is allowed.
    SecondFactorSetupRequired,
}

impl ErrorCode {
    /// The HTTP status a response with this code carries.
    pub fn status(self) -> u16 {
        match self {
            Self::BadRequest | Self::IdempotencyKeyRequired => 400,
            Self::Unauthenticated | Self::SecondFactorRequired | Self::SecondFactorInvalid => 401,
            Self::Forbidden | Self::SecondFactorSetupRequired => 403,
            Self::NotFound => 404,
            Self::MethodNotAllowed => 405,
            Self::Conflict => 409,
            Self::PreconditionFailed => 412,
            Self::PayloadTooLarge => 413,
            Self::ValidationFailed | Self::IdempotencyKeyReused => 422,
            Self::RateLimited => 429,
            Self::Internal => 500,
            Self::Unavailable | Self::AttachmentsNotConfigured => 503,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_written_in_upper_snake_case() {
        let written = serde_json::to_string(&ErrorCode::IdempotencyKeyRequired).unwrap();
        assert_eq!(written, r#""IDEMPOTENCY_KEY_REQUIRED""#);
        let read: ErrorCode = serde_json::from_str(r#""RATE_LIMITED""#).unwrap();
        assert_eq!(read, ErrorCode::RateLimited);
        assert_eq!(read.status(), 429);
        let files = serde_json::to_string(&ErrorCode::AttachmentsNotConfigured).unwrap();
        assert_eq!(files, r#""ATTACHMENTS_NOT_CONFIGURED""#);
        assert_eq!(ErrorCode::AttachmentsNotConfigured.status(), 503);
        let stale = serde_json::to_string(&ErrorCode::PreconditionFailed).unwrap();
        assert_eq!(stale, r#""PRECONDITION_FAILED""#);
        assert_eq!(ErrorCode::PreconditionFailed.status(), 412);
    }

    #[test]
    fn the_second_factor_codes_are_written_in_upper_snake_case_and_are_401() {
        for (code, written) in [
            (ErrorCode::SecondFactorRequired, r#""SECOND_FACTOR_REQUIRED""#),
            (ErrorCode::SecondFactorInvalid, r#""SECOND_FACTOR_INVALID""#),
        ] {
            assert_eq!(serde_json::to_string(&code).unwrap(), written);
            assert_eq!(serde_json::from_str::<ErrorCode>(written).unwrap(), code);
            assert_eq!(code.status(), 401);
        }
    }

    #[test]
    fn the_set_up_required_code_is_written_in_upper_snake_case_and_is_403() {
        let written = r#""SECOND_FACTOR_SETUP_REQUIRED""#;
        let code = ErrorCode::SecondFactorSetupRequired;
        assert_eq!(serde_json::to_string(&code).unwrap(), written);
        assert_eq!(serde_json::from_str::<ErrorCode>(written).unwrap(), code);
        assert_eq!(code.status(), 403);
    }

    #[test]
    fn an_error_without_details_reads_as_none() {
        let read: ApiError =
            serde_json::from_str(r#"{"code":"FORBIDDEN","message":"Not allowed."}"#).unwrap();
        assert_eq!(read, ApiError::new(ErrorCode::Forbidden, "Not allowed."));
    }
}
