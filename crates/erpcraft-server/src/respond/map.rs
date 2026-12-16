// SPDX-License-Identifier: AGPL-3.0-only
//! The one place an error becomes what the client sees: [`api_error`], with one function per
//! error type under it. Messages say what happened and what to do; they never carry SQL, paths,
//! internal messages or which part of a credential was wrong. The HTTP status always comes from
//! `ErrorCode::status`.

use erpcraft_api::{ApiError, ErrorCode, ErrorDetail};
use erpcraft_audit::AuditLogError;
use erpcraft_auth::AuthError;
use erpcraft_auth::user::UserFieldError;
use erpcraft_files::FileError;
use erpcraft_files::checks::CheckError;
use erpcraft_permissions::PermissionError;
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
        ServerError::Hidden(_) => record_error(&RecordError::NotFound),
        ServerError::History(error) => history_error(error),
        ServerError::Auth(error) => auth_error(error),
        ServerError::Database(error) => database_error(error),
        ServerError::Unauthenticated => {
            ApiError::new(ErrorCode::Unauthenticated, UNAUTHENTICATED_MESSAGE)
        }
        ServerError::BadRequest(what) => ApiError::new(ErrorCode::BadRequest, *what),
        ServerError::PayloadTooLarge => too_large(),
        ServerError::BodyRejected(rejection) => {
            if rejection.status().as_u16() == ErrorCode::PayloadTooLarge.status() {
                too_large()
            } else {
                ApiError::new(ErrorCode::BadRequest, "The body could not be read.")
            }
        }
        ServerError::Malformed { message, .. } => ApiError::new(ErrorCode::BadRequest, *message),
        ServerError::TimeOutOfRange(_) | ServerError::StoredJson { .. } => {
            ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE)
        }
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
            "The request took too long and was stopped; a write may or may not have been kept. \
             Retry it with the same idempotency key.",
        ),
        ServerError::Busy(_) => ApiError::new(
            ErrorCode::Unavailable,
            "The server is busy with changes to the same records. Try again with the same \
             idempotency key.",
        ),
        ServerError::NotReady(_) | ServerError::ReadinessFailed(_) => {
            ApiError::new(ErrorCode::Unavailable, UNAVAILABLE_MESSAGE)
        }
        ServerError::Files(error) => file_error(error),
        ServerError::AttachmentsNotConfigured => ApiError::new(
            ErrorCode::AttachmentsNotConfigured,
            "This server has no file store set up, so attachments are off. Ask an \
             administrator to set one.",
        ),
        ServerError::Permissions(error) => permission_error(error),
        ServerError::NoSignInProvider => {
            ApiError::new(ErrorCode::NotFound, NO_SIGN_IN_PROVIDER_MESSAGE)
        }
        ServerError::SignInProvider(failure) => failure.shown(),
        ServerError::SignInDirectory(failure) => failure.shown(),
        ServerError::CodeRefused(_) => {
            ApiError::new(ErrorCode::Unauthenticated, CODE_REFUSED_MESSAGE)
        }
        ServerError::Agent(refusal) => refusal.shown(),
        ServerError::TwoFactor(refusal) => refusal.shown(),
        ServerError::Meta(_) | ServerError::Internal(_) => {
            ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE)
        }
        ServerError::NoSuchRecordType => {
            ApiError::new(ErrorCode::NotFound, NO_SUCH_RECORD_TYPE_MESSAGE)
        }
    }
}

/// The text of a record type a caller may not see, whether or not it exists.
const NO_SUCH_RECORD_TYPE_MESSAGE: &str = "No such record type.";

/// The text of a start for a tenant without a sign-in provider, or for no tenant at all.
const NO_SIGN_IN_PROVIDER_MESSAGE: &str =
    "This tenant has no sign-in provider. Check its name, or sign in with a password.";

/// The text of every refused one-time code, whatever was wrong with it.
const CODE_REFUSED_MESSAGE: &str =
    "This sign-in has expired or was already used. Start signing in again.";

/// What the client sees when the caller's rights could not be read: unavailable when the
/// database can't be reached, internal otherwise.
fn permission_error(error: &PermissionError) -> ApiError {
    match error {
        PermissionError::Database(error) => database_error(error),
        _ => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
    }
}

/// What the client sees for the attachment service's error: a file that failed a check is
/// `VALIDATION_FAILED` with the check's own message (written to be shown) and the field at fault;
/// a refusal or a missing record as the record routes answer them (the attachment routes have
/// already hidden what must read as missing); the store out of reach is `UNAVAILABLE`.
fn file_error(error: &FileError) -> ApiError {
    match error {
        FileError::Rejected(check) => {
            let issue = check.to_string();
            let detail = ErrorDetail { field: rejected_field(check).to_owned(), issue };
            let error = ApiError::new(ErrorCode::ValidationFailed, check.to_string());
            error.with_details(vec![detail])
        }
        FileError::NotFound => record_error(&RecordError::NotFound),
        FileError::Refused(refusal) => record_error(&RecordError::Refused(refusal.clone())),
        FileError::Database(error) => database_error(error),
        FileError::Storage(_) => ApiError::new(ErrorCode::Unavailable, STORE_UNAVAILABLE_MESSAGE),
        _ => ApiError::new(ErrorCode::Internal, INTERNAL_MESSAGE),
    }
}

/// The text when the content store can't be reached.
const STORE_UNAVAILABLE_MESSAGE: &str =
    "The server can't reach its file store right now. Try again.";

/// The part of an upload a failed check is about: the `file_name` in the query (its name, its
/// extension and so its kind), or the `content` (empty, too large, or not what its name says).
fn rejected_field(check: &CheckError) -> &'static str {
    match check {
        CheckError::Name(_) | CheckError::NoExtension | CheckError::TypeNotAllowed { .. } => {
            FILE_NAME_FIELD
        }
        CheckError::Empty | CheckError::TooLarge { .. } | CheckError::ContentMismatch { .. } => {
            CONTENT_FIELD
        }
    }
}

/// The query field of an upload that names the file.
const FILE_NAME_FIELD: &str = "file_name";

/// What a detail names when the file's bytes are at fault.
const CONTENT_FIELD: &str = "content";

/// The body over the limit, however it was noticed.
fn too_large() -> ApiError {
    ApiError::new(
        ErrorCode::PayloadTooLarge,
        "The body is larger than the server accepts. Send less.",
    )
}

/// The text of a write whose `If-Match` names an older version of the record.
const PRECONDITION_FAILED_MESSAGE: &str = "This record was changed by someone else since you \
     read it, so your change was not saved. Read it again, then make your change.";

/// What the client sees for a record store's error.
fn record_error(error: &RecordError) -> ApiError {
    match error.for_client() {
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
        RecordError::PreconditionFailed => {
            ApiError::new(ErrorCode::PreconditionFailed, PRECONDITION_FAILED_MESSAGE)
        }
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

/// What the client sees for a history read's error: a refusal and a missing record alike, as
/// a missing record (erpcraft-audit's advice), so a refusal never tells the client the record
/// is there.
fn history_error(error: &AuditLogError) -> ApiError {
    match error {
        AuditLogError::Permission(PermissionError::Refused(_) | PermissionError::NotFound) => {
            record_error(&RecordError::NotFound)
        }
        AuditLogError::InvalidLimit => {
            ApiError::new(ErrorCode::BadRequest, "The limit must be from 1 to 100.")
        }
        AuditLogError::Permission(PermissionError::Database(error))
        | AuditLogError::Database(error) => database_error(error),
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
        AuthError::InvalidUser(field) => {
            let issue = field.to_string();
            let detail = ErrorDetail { field: user_field_name(*field).to_owned(), issue };
            invalid_fields(detail)
        }
        AuthError::WeakPassword(violation) => {
            let issue = violation.to_string();
            invalid_fields(ErrorDetail { field: PASSWORD_FIELD.to_owned(), issue })
        }
        AuthError::EmailTaken => ApiError::new(
            ErrorCode::Conflict,
            "Another user of this tenant already has this email. Use another, or find that user.",
        ),
        AuthError::NotFound => record_error(&RecordError::NotFound),
        AuthError::ProviderAccountNotLinked => ApiError::new(
            ErrorCode::Forbidden,
            "This account is not linked to a user here. Ask an administrator to open linking for \
             you.",
        ),
        // The tenant has no directory, or it changed while the directory was asked.
        AuthError::NoSignInProvider => {
            ApiError::new(ErrorCode::NotFound, NO_SIGN_IN_PROVIDER_MESSAGE)
        }
        AuthError::DirectoryUnavailable => ApiError::new(
            ErrorCode::Unavailable,
            "Your organisation's directory can't be reached right now. Try again in a moment.",
        ),
        AuthError::LastLocalAdministrator => ApiError::new(
            ErrorCode::Conflict,
            "This is the last local administrator while signing in with a password is off. Add \
             another one first.",
        ),
        AuthError::Database(error) => database_error(error),
        _ => two_factor_error(error),
    }
}

/// What the client sees for erpcraft-auth's two-factor refusals, and `INTERNAL` for the rest.
fn two_factor_error(error: &AuthError) -> ApiError {
    let (code, message) = match error {
        AuthError::SecondFactorRequired => (
            ErrorCode::SecondFactorRequired,
            "Enter the code from your authenticator app, or one of your recovery codes, and sign \
             in again with it.",
        ),
        AuthError::SecondFactorRefused => (
            ErrorCode::SecondFactorInvalid,
            "The code is wrong, already used or too old. Enter the newest code from your \
             authenticator app, or an unused recovery code.",
        ),
        // Only when no key was given to erpcraft-auth; the routes name why first.
        AuthError::SecondFactorUnavailable => (
            ErrorCode::Unavailable,
            "Codes from an authenticator app can't be checked on this server right now. Use one \
             of your recovery codes, or tell your administrator.",
        ),
        AuthError::TwoFactorAlreadyOn => (
            ErrorCode::Conflict,
            "Two-factor sign-in is already on. Turn it off first to set it up again.",
        ),
        AuthError::TwoFactorNotOn => {
            (ErrorCode::Conflict, "Two-factor sign-in is off. Set it up first.")
        }
        AuthError::TwoFactorNotStarted => (
            ErrorCode::Conflict,
            "Two-factor sign-in is not being set up. Start setting it up, then confirm with the \
             first code from your app.",
        ),
        AuthError::CurrentPasswordRequired => {
            let issue = CURRENT_PASSWORD_REQUIRED.to_owned();
            return invalid_fields(ErrorDetail { field: CURRENT_PASSWORD_FIELD.to_owned(), issue });
        }
        AuthError::DirectoryPasswordRequired => return directory_password_required(),
        _ => (ErrorCode::Internal, INTERNAL_MESSAGE),
    };
    ApiError::new(code, message)
}

/// The body field that holds the current password.
const CURRENT_PASSWORD_FIELD: &str = "current_password";

/// What a 422 for a missing current password says of the field.
const CURRENT_PASSWORD_REQUIRED: &str = "is required to set up two-factor sign-in";

/// The set-up body's field that holds the directory user name.
const USER_NAME_FIELD: &str = "user_name";

/// The field of a user administration body that holds a password.
const PASSWORD_FIELD: &str = "password";

/// A validation failure naming one field.
fn invalid_fields(detail: ErrorDetail) -> ApiError {
    ApiError::new(ErrorCode::ValidationFailed, "Some fields are not valid; details names them.")
        .with_details(vec![detail])
}

/// A set-up that came without the person's directory user name and password.
fn directory_password_required() -> ApiError {
    let missing =
        |field: &str, issue: &str| ErrorDetail { field: field.to_owned(), issue: issue.to_owned() };
    ApiError::new(ErrorCode::ValidationFailed, "Some fields are not valid; details names them.")
        .with_details(vec![
            missing(USER_NAME_FIELD, "enter the user name you sign in to your directory with"),
            missing(CURRENT_PASSWORD_FIELD, "enter the password of your directory account"),
        ])
}

/// The body field (and User record field) erpcraft-auth refused.
fn user_field_name(field: UserFieldError) -> &'static str {
    match field {
        UserFieldError::Email => "email",
        UserFieldError::FullName => "full_name",
        UserFieldError::Language => "language",
        UserFieldError::TimeZone => "time_zone",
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
    use erpcraft_auth::password::PolicyViolation;
    use erpcraft_auth::{CredentialRefusal, TokenRefusal};
    use erpcraft_core::permissions::Refusal;

    use super::*;
    use crate::auth::{DirectoryFailure, ProviderFailure};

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
            (ServerError::NoSignInProvider, ErrorCode::NotFound, 404),
            (ServerError::CodeRefused(TokenRefusal::Reused), ErrorCode::Unauthenticated, 401),
            (
                ServerError::SignInProvider(ProviderFailure::NoPublicUrl),
                ErrorCode::Unavailable,
                503,
            ),
            (ServerError::Auth(AuthError::ProviderAccountNotLinked), ErrorCode::Forbidden, 403),
            (ServerError::Auth(AuthError::NoSignInProvider), ErrorCode::NotFound, 404),
            (ServerError::Auth(AuthError::DirectoryUnavailable), ErrorCode::Unavailable, 503),
            (ServerError::SignInDirectory(DirectoryFailure::Busy), ErrorCode::Unavailable, 503),
            (ServerError::Auth(AuthError::LastLocalAdministrator), ErrorCode::Conflict, 409),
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
        let stale = ServerError::Records(RecordError::PreconditionFailed);
        assert_eq!(code(&stale), (ErrorCode::PreconditionFailed, 412));
        assert!(api_error(&stale).message.contains("Read it again"));
        let detail = ErrorDetail { field: "abbr".to_owned(), issue: "required".to_owned() };
        let invalid = api_error(&ServerError::Records(RecordError::Invalid(vec![detail.clone()])));
        assert_eq!((invalid.code, invalid.details), (ErrorCode::ValidationFailed, vec![detail]));
    }

    #[test]
    fn a_hidden_record_reads_exactly_like_a_missing_one() {
        let hidden = api_error(&ServerError::Hidden(RecordError::Refused(Refusal::NoRule)));
        let missing = api_error(&ServerError::Records(RecordError::NotFound));
        assert_eq!(
            (hidden.code, hidden.message, hidden.details),
            (missing.code, missing.message, missing.details)
        );
    }

    #[test]
    fn a_refused_or_missing_history_reads_exactly_like_a_missing_record() {
        let missing = api_error(&ServerError::Records(RecordError::NotFound));
        let refused = PermissionError::Refused(Refusal::NoRule);
        for error in [refused, PermissionError::NotFound] {
            let shown = api_error(&ServerError::History(AuditLogError::Permission(error)));
            assert_eq!(shown, missing);
        }
        let limit = api_error(&ServerError::History(AuditLogError::InvalidLimit));
        assert_eq!(limit.code, ErrorCode::BadRequest);
        let gone = AuditLogError::Database(sqlx::Error::PoolTimedOut);
        assert_eq!(api_error(&ServerError::History(gone)).code, ErrorCode::Unavailable);
    }

    #[test]
    fn an_unknown_record_type_is_404_and_lost_rights_are_unavailable_or_internal() {
        let missing = api_error(&ServerError::NoSuchRecordType);
        let expected = (ErrorCode::NotFound, 404, "No such record type.");
        assert_eq!((missing.code, missing.code.status(), missing.message.as_str()), expected);
        let gone = ServerError::Permissions(PermissionError::Database(sqlx::Error::PoolTimedOut));
        assert_eq!(api_error(&gone).code, ErrorCode::Unavailable);
        let odd = ServerError::Permissions(PermissionError::NotFound);
        assert_eq!(api_error(&odd).code, ErrorCode::Internal);
    }

    #[test]
    fn a_malformed_request_says_what_was_expected_and_keeps_its_cause() {
        let cause = "x".parse::<i64>().unwrap_err();
        let error = ServerError::malformed("The id is not a whole number.", cause);
        let shown = api_error(&error);
        let expected = (ErrorCode::BadRequest, "The id is not a whole number.");
        assert_eq!((shown.code, shown.message.as_str()), expected);
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn a_stored_response_that_is_not_json_is_internal_and_keeps_its_cause() {
        let source = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        let error = ServerError::StoredJson { what: "not JSON", source };
        let shown = api_error(&error);
        assert_eq!((shown.code, shown.message.as_str()), (ErrorCode::Internal, INTERNAL_MESSAGE));
        assert!(std::error::Error::source(&error).is_some());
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
    fn user_administration_refusals_name_the_field_and_never_its_value() {
        let email = api_error(&ServerError::Auth(AuthError::InvalidUser(UserFieldError::Email)));
        assert_eq!((email.code, email.code.status()), (ErrorCode::ValidationFailed, 422));
        let fields: Vec<&str> = email.details.iter().map(|detail| detail.field.as_str()).collect();
        assert_eq!(fields, ["email"]);
        let short = PolicyViolation::TooShort { min: 12 };
        let weak = api_error(&ServerError::Auth(AuthError::WeakPassword(short)));
        let fields: Vec<&str> = weak.details.iter().map(|detail| detail.field.as_str()).collect();
        assert_eq!((weak.code, fields), (ErrorCode::ValidationFailed, vec!["password"]));
        let taken = api_error(&ServerError::Auth(AuthError::EmailTaken));
        assert_eq!((taken.code, taken.code.status()), (ErrorCode::Conflict, 409));
        let missing = api_error(&ServerError::Auth(AuthError::NotFound));
        assert_eq!(missing, api_error(&ServerError::Records(RecordError::NotFound)));
    }

    #[test]
    fn a_refused_file_is_a_validation_failure_with_its_message_and_field() {
        let too_large = CheckError::TooLarge { max: 10 };
        let shown = api_error(&ServerError::Files(FileError::Rejected(too_large.clone())));
        assert_eq!((shown.code, shown.code.status()), (ErrorCode::ValidationFailed, 422));
        assert_eq!(shown.message, too_large.to_string());
        let fields: Vec<&str> = shown.details.iter().map(|detail| detail.field.as_str()).collect();
        assert_eq!(fields, ["content"]);
        let kind = CheckError::TypeNotAllowed { extension: "svg".to_owned() };
        let shown = api_error(&ServerError::Files(FileError::Rejected(kind)));
        let fields: Vec<&str> = shown.details.iter().map(|detail| detail.field.as_str()).collect();
        assert_eq!(fields, ["file_name"]);
    }

    #[test]
    fn attachments_without_a_store_are_503_and_a_missing_file_reads_as_a_missing_record() {
        let off = api_error(&ServerError::AttachmentsNotConfigured);
        assert_eq!((off.code, off.code.status()), (ErrorCode::AttachmentsNotConfigured, 503));
        let missing = api_error(&ServerError::Files(FileError::NotFound));
        assert_eq!(missing, api_error(&ServerError::Records(RecordError::NotFound)));
        let corrupt = api_error(&ServerError::Files(FileError::ContentCorrupt));
        let expected = (ErrorCode::Internal, INTERNAL_MESSAGE);
        assert_eq!((corrupt.code, corrupt.message.as_str()), expected);
    }

    #[test]
    fn two_factor_refusals_have_their_codes_and_a_missing_password_names_its_field() {
        let table = [
            (AuthError::SecondFactorRequired, ErrorCode::SecondFactorRequired, 401),
            (AuthError::SecondFactorRefused, ErrorCode::SecondFactorInvalid, 401),
            (AuthError::SecondFactorUnavailable, ErrorCode::Unavailable, 503),
            (AuthError::TwoFactorAlreadyOn, ErrorCode::Conflict, 409),
            (AuthError::TwoFactorNotOn, ErrorCode::Conflict, 409),
            (AuthError::TwoFactorNotStarted, ErrorCode::Conflict, 409),
            (AuthError::CurrentPasswordRequired, ErrorCode::ValidationFailed, 422),
            (AuthError::DirectoryPasswordRequired, ErrorCode::ValidationFailed, 422),
        ];
        for (error, expected, status) in table {
            assert_eq!(code(&ServerError::Auth(error)), (expected, status));
        }
        let missing = api_error(&ServerError::Auth(AuthError::CurrentPasswordRequired));
        let fields: Vec<&str> =
            missing.details.iter().map(|detail| detail.field.as_str()).collect();
        assert_eq!(fields, ["current_password"]);
        // A code refused never reads as a password refused, and neither names the code.
        let wrong = AuthError::InvalidCredentials(CredentialRefusal::WrongPassword);
        let refused = api_error(&ServerError::Auth(AuthError::SecondFactorRefused));
        assert_ne!(refused, api_error(&ServerError::Auth(wrong)));
    }

    #[test]
    fn internal_failures_say_nothing_of_their_cause() {
        let error = ServerError::Database(sqlx::Error::Protocol("SELECT secret".to_owned()));
        let shown = api_error(&error);
        assert_eq!(shown.message, INTERNAL_MESSAGE);
        assert!(!shown.message.contains("SELECT"));
    }
}
