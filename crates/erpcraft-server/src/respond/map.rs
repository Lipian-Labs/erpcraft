// SPDX-License-Identifier: AGPL-3.0-only
//! The one place an error becomes what the client sees: [`api_error`], with one function per
//! error type under it. Messages say what happened and what to do; they never carry SQL, paths,
//! internal messages or which part of a credential was wrong. The HTTP status always comes from
//! `ErrorCode::status`.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_auth::AuthError;
use erpcraft_records::RecordError;

use super::error::ServerError;
use crate::db::is_unavailable;

/// The text of every failure the server can't explain to the client; the log has the cause.
pub(crate) const INTERNAL_MESSAGE: &str =
    "The server failed. Try again later; if it keeps failing, report the request id.";

/// The text when the database can't be reached.
const UNAVAILABLE_MESSAGE: &str = "The server can't reach its database right now. Try again.";

/// The text of every refused credential, whatever was wrong with it.
const UNAUTHENTICATED_MESSAGE: &str =
    "Sign in first: send a valid access token or API key as a bearer token, and the tenant.";

/// What the client sees for `error`.
pub(crate) fn api_error(error: &ServerError) -> ApiError {
    match error {
        ServerError::Records(error) => record_error(error),
        ServerError::Auth(error) => auth_error(error),
        ServerError::Database(error) => database_error(error),
        ServerError::Unauthenticated => {
            ApiError::new(ErrorCode::Unauthenticated, UNAUTHENTICATED_MESSAGE)
        }
        ServerError::BadRequest(what) => ApiError::new(ErrorCode::BadRequest, *what),
        ServerError::PayloadTooLarge => ApiError::new(
            ErrorCode::PayloadTooLarge,
            "The body is larger than the server accepts. Send less.",
        ),
        ServerError::NotFound => ApiError::new(ErrorCode::NotFound, "No such route."),
        ServerError::MethodNotAllowed => ApiError::new(
            ErrorCode::MethodNotAllowed,
            "This route does not take this method; the Allow header lists those it takes.",
        ),
        ServerError::IdempotencyKeyRequired => ApiError::new(
            ErrorCode::IdempotencyKeyRequired,
            "Writes need an idempotency-key header: 1 to 128 visible ASCII characters, made \
             once per change and sent again with every retry of it.",
        ),
        ServerError::IdempotencyKeyReused => ApiError::new(
            ErrorCode::IdempotencyKeyReused,
            "This idempotency key was used for a different request. Make a new key for a new \
             change.",
        ),
        ServerError::RateLimited { .. } => ApiError::new(
            ErrorCode::RateLimited,
            "Too many requests. Wait for the seconds the Retry-After header gives.",
        ),
        ServerError::Timeout => ApiError::new(
            ErrorCode::Unavailable,
            "The request took too long and was stopped; nothing it started was kept. Try again.",
        ),
        ServerError::Busy(_) => ApiError::new(
            ErrorCode::Unavailable,
            "The server is busy with changes to the same records. Try again with the same \
             idempotency key.",
        ),
        ServerError::NotReady(_) | ServerError::ReadinessFailed(_) => {
            ApiError::new(ErrorCode::Unavailable, UNAVAILABLE_MESSAGE)
        }
        ServerError::Internal(_) => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
    }
}

/// What the client sees for a record store's error.
fn record_error(error: &RecordError) -> ApiError {
    match error {
        RecordError::UnknownRecordType(_) => {
            ApiError::new(ErrorCode::NotFound, "No such record type.")
        }
        RecordError::NotFound => ApiError::new(ErrorCode::NotFound, "No such record."),
        RecordError::Refused(_) => ApiError::new(
            ErrorCode::Forbidden,
            "You are not allowed to do this. Ask an administrator for the role it needs.",
        ),
        RecordError::Invalid(details) => ApiError::new(
            ErrorCode::ValidationFailed,
            "Some fields are not valid; details names them.",
        )
        .with_details(details.clone()),
        RecordError::Conflict(message) => ApiError::new(ErrorCode::Conflict, message.clone()),
        RecordError::BadCursor => ApiError::new(
            ErrorCode::BadRequest,
            "The cursor is not one this list gave. Start again from the first page.",
        ),
        RecordError::NotAllowedHere(message) => {
            ApiError::new(ErrorCode::MethodNotAllowed, *message)
        }
        RecordError::Database(error) => database_error(error),
        RecordError::Schema(_) => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
        #[allow(unreachable_patterns, reason = "erpcraft-records may add variants")]
        _ => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
    }
}

/// What the client sees for the sign-in service's error.
fn auth_error(error: &AuthError) -> ApiError {
    match error {
        AuthError::InvalidCredentials(_) => ApiError::new(
            ErrorCode::Unauthenticated,
            "Invalid credentials. Check the tenant, the email and the password.",
        ),
        AuthError::TokenRefused(_) => {
            ApiError::new(ErrorCode::Unauthenticated, UNAUTHENTICATED_MESSAGE)
        }
        AuthError::AccountLocked { .. } | AuthError::RateLimited { .. } => ApiError::new(
            ErrorCode::RateLimited,
            "Too many failed sign-ins. Wait for the seconds the Retry-After header gives.",
        ),
        AuthError::Database(error) => database_error(error),
        _ => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
    }
}

/// What the client sees for a database error: unavailable when the database can't be reached,
/// internal otherwise.
fn database_error(error: &sqlx::Error) -> ApiError {
    if is_unavailable(error) {
        ApiError::new(ErrorCode::Unavailable, UNAVAILABLE_MESSAGE)
    } else {
        ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE)
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorDetail;
    use erpcraft_auth::{CredentialRefusal, TokenRefusal};

    use super::*;

    fn code(error: &ServerError) -> (ErrorCode, u16) {
        let code = api_error(error).code;
        (code, code.status())
    }

    #[test]
    fn each_error_class_has_its_code_and_status() {
        let table = [
            (ServerError::Unauthenticated, ErrorCode::Unauthenticated, 401),
            (ServerError::BadRequest("x"), ErrorCode::BadRequest, 400),
            (ServerError::PayloadTooLarge, ErrorCode::PayloadTooLarge, 413),
            (ServerError::NotFound, ErrorCode::NotFound, 404),
            (ServerError::MethodNotAllowed, ErrorCode::MethodNotAllowed, 405),
            (ServerError::IdempotencyKeyRequired, ErrorCode::IdempotencyKeyRequired, 400),
            (ServerError::IdempotencyKeyReused, ErrorCode::IdempotencyKeyReused, 422),
            (ServerError::RateLimited { retry_after_secs: 3 }, ErrorCode::RateLimited, 429),
            (ServerError::Timeout, ErrorCode::Unavailable, 503),
            (ServerError::NotReady("x"), ErrorCode::Unavailable, 503),
            (ServerError::Internal("x"), ErrorCode::Internal, 500),
            (ServerError::Database(sqlx::Error::PoolTimedOut), ErrorCode::Unavailable, 503),
            (ServerError::Database(sqlx::Error::RowNotFound), ErrorCode::Internal, 500),
        ];
        for (error, expected, status) in table {
            assert_eq!(code(&error), (expected, status), "{error:?}");
        }
    }

    #[test]
    fn record_errors_keep_their_distinctions() {
        let table = [
            (RecordError::NotFound, ErrorCode::NotFound),
            (RecordError::BadCursor, ErrorCode::BadRequest),
            (RecordError::Conflict("Name taken.".to_owned()), ErrorCode::Conflict),
            (RecordError::NotAllowedHere("no create"), ErrorCode::MethodNotAllowed),
            (RecordError::Database(sqlx::Error::PoolClosed), ErrorCode::Unavailable),
        ];
        for (error, expected) in table {
            assert_eq!(code(&ServerError::Records(error)).0, expected);
        }
        let detail = ErrorDetail { field: "abbr".to_owned(), issue: "required".to_owned() };
        let invalid = api_error(&ServerError::Records(RecordError::Invalid(vec![detail.clone()])));
        assert_eq!((invalid.code, invalid.details), (ErrorCode::ValidationFailed, vec![detail]));
    }

    #[test]
    fn every_refused_credential_reads_the_same_and_names_no_part() {
        let token = api_error(&ServerError::Auth(AuthError::TokenRefused(TokenRefusal::Expired)));
        let missing = api_error(&ServerError::Unauthenticated);
        assert_eq!(token, missing);
        let wrong = AuthError::InvalidCredentials(CredentialRefusal::WrongPassword);
        let unknown = AuthError::InvalidCredentials(CredentialRefusal::UnknownEmail);
        assert_eq!(api_error(&ServerError::Auth(wrong)), api_error(&ServerError::Auth(unknown)));
    }

    #[test]
    fn internal_failures_say_nothing_of_their_cause() {
        let error = ServerError::Database(sqlx::Error::Protocol("SELECT secret".to_owned()));
        let shown = api_error(&error);
        assert_eq!(shown.message, INTERNAL_MESSAGE);
        assert!(!shown.message.contains("SELECT"));
    }
}
