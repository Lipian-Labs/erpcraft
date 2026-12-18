// SPDX-License-Identifier: AGPL-3.0-only
//! What the client sees for erpcraft-auth's two-factor refusals: a code required, wrong or not
//! checkable; already on, not on, not being set up; required by the organisation, so not to be
//! turned off; a missing current password. Split from `map.rs`, which calls [`two_factor_error`]
//! for every erpcraft-auth error it does not map itself. This server's own refusals are
//! `crate::two_factor::TwoFactorRefusal`'s.

use erpcraft_api::{ApiError, ErrorCode, ErrorDetail};
use erpcraft_auth::AuthError;

use super::map::{INTERNAL_MESSAGE, invalid_fields};

/// What the client sees for erpcraft-auth's two-factor refusals, and `INTERNAL` for the rest.
pub(super) fn two_factor_error(error: &AuthError) -> ApiError {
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
        AuthError::TwoFactorRequiredByTenant => (
            ErrorCode::Conflict,
            "Your organisation requires two-factor sign-in, so it can't be turned off.",
        ),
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

#[cfg(test)]
mod tests {
    use erpcraft_auth::CredentialRefusal;

    use super::*;
    use crate::respond::{ServerError, api_error};

    #[test]
    fn two_factor_refusals_have_their_codes_and_a_missing_password_names_its_field() {
        let table = [
            (AuthError::SecondFactorRequired, ErrorCode::SecondFactorRequired, 401),
            (AuthError::SecondFactorRefused, ErrorCode::SecondFactorInvalid, 401),
            (AuthError::SecondFactorUnavailable, ErrorCode::Unavailable, 503),
            (AuthError::TwoFactorAlreadyOn, ErrorCode::Conflict, 409),
            (AuthError::TwoFactorNotOn, ErrorCode::Conflict, 409),
            (AuthError::TwoFactorNotStarted, ErrorCode::Conflict, 409),
            (AuthError::TwoFactorRequiredByTenant, ErrorCode::Conflict, 409),
            (AuthError::CurrentPasswordRequired, ErrorCode::ValidationFailed, 422),
            (AuthError::DirectoryPasswordRequired, ErrorCode::ValidationFailed, 422),
        ];
        for (error, expected, status) in table {
            let shown = api_error(&ServerError::Auth(error));
            assert_eq!((shown.code, shown.code.status()), (expected, status));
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
}
