// SPDX-License-Identifier: AGPL-3.0-only
//! What the screens are told about a failed call: the client's [`ClientError`] as the model's
//! [`Failure`]. A write that may have been applied is [`Failure::OutcomeUnknown`] (the form
//! offers Retry), never [`Failure::Unreachable`], which says it certainly was not; so is a
//! two-factor change ([`Kind::Change`]) whose result may not have arrived. A refusal with an
//! error code this build does not know (a newer server's) is [`Failure::RefusedUnknown`] with the
//! server's message, never [`Failure::Unreachable`]: the server was reached, and it refused. A
//! write the client refused before sending ([`ClientError::AmbiguousLink`]) is
//! [`Failure::NotSent`], never a refusal by the server: to a retry it says nothing of the first
//! attempt, which stays not known with its key (#129).

use std::ops::Range;

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_client::ClientError;
use erpcraft_ui_model::{Failure, Request};

/// What the user is told when a record's name cannot be put in a URL (empty, `.` or `..`).
const UNADDRESSABLE_NAME: &str = "This record cannot be opened by its name.";

/// What the user is told when a write was refused before sending because a link it would send
/// has no single id ([`ClientError::AmbiguousLink`]). It may answer a retry as well as a first
/// attempt, so it says only that this send did not go, never that the change was not saved.
const LINKS_CHANGED: &str =
    "This record's links changed while it was open, so this change was not sent.";

/// The statuses of a successful answer.
const SUCCESS: Range<u16> = 200..300;

/// The statuses of a server error, which says the server failed rather than refused.
const SERVER_ERRORS: Range<u16> = 500..600;

/// Whether a request changes anything on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Changes nothing: the sign-ins and sign-out aside, a read, a list, a description or the
    /// sign-in methods.
    Read,
    /// A create, update, replace or delete: sent with an idempotency key.
    Write,
    /// A two-factor change (set-up, confirm, new recovery codes, turning it off): sent with no
    /// key and never retried, since a code works once, and its result may be lost after it was
    /// applied.
    Change,
}

impl Kind {
    /// The kind of `request`.
    pub(super) fn of(request: &Request) -> Self {
        match request {
            Request::Create { .. }
            | Request::Update { .. }
            | Request::ReplaceSingle { .. }
            | Request::Delete { .. } => Self::Write,
            Request::SetUpTwoFactor(_)
            | Request::ConfirmTwoFactor(_)
            | Request::NewRecoveryCodes(_)
            | Request::TurnOffTwoFactor(_) => Self::Change,
            Request::SignIn(_)
            | Request::DirectorySignIn(_)
            | Request::SignOut
            | Request::SignInMethods { .. }
            | Request::ProviderSignIn { .. }
            | Request::CancelProviderSignIn { .. }
            | Request::RecordTypes
            | Request::Describe { .. }
            | Request::List { .. }
            | Request::Read { .. }
            | Request::ReadSingle { .. }
            | Request::TwoFactorStatus => Self::Read,
        }
    }
}

/// A failed sign-in: the server's refusal is the form's (a wrong password), one with a code
/// this build does not know too; anything else means the server was not reached or its answer
/// not read.
pub(super) fn sign_in_failure(cause: &ClientError) -> Failure {
    match cause {
        ClientError::Api { error, .. } => Failure::Refused(error.clone()),
        _ => refused_unknown(cause).unwrap_or(Failure::Unreachable),
    }
}

/// A failed call of a signed-in session (after any refresh). A write or a two-factor change
/// that may have been applied is [`Failure::OutcomeUnknown`]. A refused or replaced session
/// signs the user out: for a request bound to a session that a sign-in or sign-out replaced
/// ([`ClientError::SessionChanged`]) the model has already left the screen that asked for it,
/// so the answer is a late one and is dropped.
pub(super) fn call_failure(cause: &ClientError, kind: Kind) -> Failure {
    if kind != Kind::Read && may_have_been_applied(cause) {
        return Failure::OutcomeUnknown;
    }
    match cause {
        ClientError::Api { error, .. } if error.code == ErrorCode::Unauthenticated => {
            Failure::SignedOut
        }
        ClientError::Api { error, .. } => Failure::Refused(error.clone()),
        ClientError::NotSignedIn
        | ClientError::RefreshSpent
        | ClientError::CredentialsChanged
        | ClientError::SessionChanged => Failure::SignedOut,
        ClientError::InvalidPath(_) => {
            Failure::Refused(ApiError::new(ErrorCode::BadRequest, UNADDRESSABLE_NAME))
        }
        // Nothing was sent. A first attempt's record is stale as far as its links go, so the
        // form reads it again, as after a `412`; a retry leaves the first attempt not known,
        // with its key, since it may have been applied (#129).
        ClientError::AmbiguousLink { .. } => {
            Failure::NotSent(ApiError::new(ErrorCode::PreconditionFailed, LINKS_CHANGED))
        }
        _ => refused_unknown(cause).unwrap_or(Failure::Unreachable),
    }
}

/// A failed second send of `request`, after an expired token and a successful refresh: as
/// [`call_failure`], but a set-up refused `UNAUTHENTICATED` again, with a fresh access token, was
/// refused for its current password (the server answers a wrong one with that code too): the
/// session is fine, so that is the server's refusal, not a sign-out.
pub(super) fn resent_failure(cause: &ClientError, request: &Request) -> Failure {
    if let (Request::SetUpTwoFactor(_), ClientError::Api { error, .. }) = (request, cause)
        && error.code == ErrorCode::Unauthenticated
        && !may_have_been_applied(cause)
    {
        return Failure::Refused(error.clone());
    }
    call_failure(cause, Kind::of(request))
}

/// A refusal with an error code this build does not know, as [`Failure::RefusedUnknown`] with the
/// server's message; `None` for any other error, and for a server error (`5xx`), which says the
/// server failed rather than refused, whatever its code.
fn refused_unknown(cause: &ClientError) -> Option<Failure> {
    match cause {
        ClientError::UnknownCode { status, message, .. } if !SERVER_ERRORS.contains(status) => {
            Some(Failure::RefusedUnknown(message.clone()))
        }
        _ => None,
    }
}

/// Whether a write that failed this way may have been applied: the client says the outcome is
/// not known (no answer to a request that may have been sent, a server error), or a success
/// status came whose body could not be read or converted (applied, but with no record to show:
/// a retry with the same key gets the stored answer).
fn may_have_been_applied(cause: &ClientError) -> bool {
    let answered_success = cause.status().is_some_and(|status| SUCCESS.contains(&status));
    let unconverted_answer = matches!(cause, ClientError::Convert { idempotency_key: Some(_), .. });
    cause.outcome_unknown() || answered_success || unconverted_answer
}

/// Whether a failed call is tried once more after a refresh: refused for an expired access
/// token, and not a write whose outcome is already not known (an earlier try may have applied
/// it before the last one was refused for the token: only a retry with its key can tell, so it
/// is answered [`Failure::OutcomeUnknown`] at once).
pub(super) fn needs_refresh(cause: &ClientError) -> bool {
    cause.code() == Some(ErrorCode::Unauthenticated) && !cause.outcome_unknown()
}

/// A failed refresh after an expired access token. A refresh token that may have been spent
/// ([`ClientError::refresh_token_spent`]), a session that is gone or replaced, or the server
/// refusing the refresh token (`UNAUTHENTICATED`, or `FORBIDDEN` for a user who may no longer
/// sign in) means a new sign-in is needed. Otherwise the token is still good and the request
/// was refused before it did anything: the server's refusal is shown (a rate limit, or one with
/// a code this build does not know), or the server is unreachable.
pub(super) fn refresh_failure(cause: &ClientError) -> Failure {
    if cause.refresh_token_spent() {
        return Failure::SignedOut;
    }
    match cause {
        ClientError::NotSignedIn
        | ClientError::CredentialsChanged
        | ClientError::SessionChanged => Failure::SignedOut,
        ClientError::Api { error, .. }
            if matches!(error.code, ErrorCode::Unauthenticated | ErrorCode::Forbidden) =>
        {
            Failure::SignedOut
        }
        ClientError::Api { error, .. } => Failure::Refused(error.clone()),
        _ => refused_unknown(cause).unwrap_or(Failure::Unreachable),
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_ui_model::{OneTimeCode, SetUpProof, TwoFactorConfirm};

    use super::*;

    fn api_error(status: u16, code: ErrorCode) -> ClientError {
        ClientError::Api {
            status,
            error: ApiError::new(code, "Refused."),
            request_id: None,
            idempotency_key: None,
        }
    }

    fn http(status: u16) -> ClientError {
        ClientError::Http { status, request_id: None, idempotency_key: None }
    }

    fn refused(code: ErrorCode) -> Failure {
        Failure::Refused(ApiError::new(code, "Refused."))
    }

    #[test]
    fn a_write_that_may_have_been_applied_is_not_known() {
        let unread_success =
            ClientError::Decode { status: 200, source: None, idempotency_key: None };
        for cause in [api_error(503, ErrorCode::Unavailable), http(502), unread_success] {
            assert_eq!(call_failure(&cause, Kind::Write), Failure::OutcomeUnknown, "{cause:?}");
        }
    }

    #[test]
    fn the_same_failures_of_a_read_are_unreachable_or_the_servers_refusal() {
        let unread_success =
            ClientError::Decode { status: 200, source: None, idempotency_key: None };
        assert_eq!(
            call_failure(&api_error(503, ErrorCode::Unavailable), Kind::Read),
            refused(ErrorCode::Unavailable)
        );
        assert_eq!(call_failure(&http(502), Kind::Read), Failure::Unreachable);
        assert_eq!(call_failure(&unread_success, Kind::Read), Failure::Unreachable);
    }

    #[test]
    fn only_a_plain_expired_token_is_refreshed() {
        let expired = api_error(401, ErrorCode::Unauthenticated);
        assert!(needs_refresh(&expired));
        let after_a_lost_try = ClientError::EarlierTryMayHaveApplied { last: Box::new(expired) };
        assert!(!needs_refresh(&after_a_lost_try));
        assert!(!needs_refresh(&api_error(503, ErrorCode::Unavailable)));
        assert!(!needs_refresh(&api_error(412, ErrorCode::PreconditionFailed)));
    }

    #[test]
    fn a_write_refused_after_a_try_that_may_have_applied_is_not_known() {
        for last in [
            api_error(401, ErrorCode::Unauthenticated),
            api_error(412, ErrorCode::PreconditionFailed),
        ] {
            let cause = ClientError::EarlierTryMayHaveApplied { last: Box::new(last) };
            assert_eq!(call_failure(&cause, Kind::Write), Failure::OutcomeUnknown, "{cause:?}");
        }
    }

    #[test]
    fn a_stale_write_is_the_servers_refusal() {
        let stale = api_error(412, ErrorCode::PreconditionFailed);
        assert_eq!(call_failure(&stale, Kind::Write), refused(ErrorCode::PreconditionFailed));
    }

    #[test]
    fn a_refused_write_was_not_applied() {
        let invalid = api_error(422, ErrorCode::ValidationFailed);
        assert_eq!(call_failure(&invalid, Kind::Write), refused(ErrorCode::ValidationFailed));
        assert_eq!(call_failure(&http(404), Kind::Write), Failure::Unreachable);
    }

    #[test]
    fn a_session_refused_or_replaced_signs_out() {
        for kind in [Kind::Read, Kind::Write] {
            let expired = api_error(401, ErrorCode::Unauthenticated);
            assert_eq!(call_failure(&expired, kind), Failure::SignedOut);
            assert_eq!(call_failure(&ClientError::SessionChanged, kind), Failure::SignedOut);
            assert_eq!(call_failure(&ClientError::NotSignedIn, kind), Failure::SignedOut);
        }
    }

    #[test]
    fn a_name_that_cannot_be_addressed_is_refused_locally() {
        let failed = call_failure(&ClientError::InvalidPath("..".to_owned()), Kind::Read);
        assert_eq!(
            failed,
            Failure::Refused(ApiError::new(ErrorCode::BadRequest, UNADDRESSABLE_NAME))
        );
    }

    #[test]
    fn a_write_whose_links_have_no_single_id_is_not_sent_and_stale() {
        let ambiguous = ClientError::AmbiguousLink { field: "lines[0].company".to_owned() };
        assert_eq!(
            call_failure(&ambiguous, Kind::Write),
            Failure::NotSent(ApiError::new(ErrorCode::PreconditionFailed, LINKS_CHANGED))
        );
    }

    #[test]
    fn a_refused_sign_in_is_the_forms() {
        let wrong = api_error(401, ErrorCode::Unauthenticated);
        assert_eq!(sign_in_failure(&wrong), refused(ErrorCode::Unauthenticated));
        assert_eq!(sign_in_failure(&http(502)), Failure::Unreachable);
    }

    /// The two refusals of a sign-in for its second factor: both `401`, as an expired session's
    /// is, and neither ever read as one.
    fn second_factor_refusals() -> [ClientError; 2] {
        [
            api_error(401, ErrorCode::SecondFactorRequired),
            api_error(401, ErrorCode::SecondFactorInvalid),
        ]
    }

    #[test]
    fn a_sign_in_refused_for_its_second_factor_is_the_forms() {
        for (cause, code) in second_factor_refusals()
            .into_iter()
            .zip([ErrorCode::SecondFactorRequired, ErrorCode::SecondFactorInvalid])
        {
            assert_eq!(sign_in_failure(&cause), refused(code), "{cause:?}");
        }
    }

    #[test]
    fn a_second_factor_refusal_is_never_an_expired_session() {
        for cause in second_factor_refusals() {
            assert!(!needs_refresh(&cause), "{cause:?}");
            let code = cause.code().unwrap();
            for kind in [Kind::Read, Kind::Write, Kind::Change] {
                assert_eq!(call_failure(&cause, kind), refused(code), "{cause:?}");
            }
            assert_eq!(refresh_failure(&cause), refused(code), "{cause:?}");
        }
    }

    #[test]
    fn a_factor_the_organisation_requires_is_the_servers_refusal_and_keeps_the_session() {
        // The screens open the two-factor set-up on this refusal; the session must go on.
        let cause = api_error(403, ErrorCode::SecondFactorSetupRequired);
        let expected = refused(ErrorCode::SecondFactorSetupRequired);
        assert!(!needs_refresh(&cause));
        for kind in [Kind::Read, Kind::Write, Kind::Change] {
            assert_eq!(call_failure(&cause, kind), expected, "{kind:?}");
        }
        let list = Request::List { path: "companies".to_owned(), cursor: None };
        assert_eq!(resent_failure(&cause, &list), expected);
        assert_eq!(refresh_failure(&cause), expected);
    }

    #[test]
    fn a_refresh_that_needs_a_new_sign_in_signs_out() {
        for cause in [
            ClientError::RefreshSpent,
            http(502),
            api_error(401, ErrorCode::Unauthenticated),
            api_error(403, ErrorCode::Forbidden),
            ClientError::SessionChanged,
            ClientError::NotSignedIn,
            ClientError::CredentialsChanged,
        ] {
            assert_eq!(refresh_failure(&cause), Failure::SignedOut, "{cause:?}");
        }
    }

    #[test]
    fn a_refresh_refused_with_the_token_still_good_shows_the_refusal() {
        assert_eq!(
            refresh_failure(&api_error(429, ErrorCode::RateLimited)),
            refused(ErrorCode::RateLimited)
        );
    }

    #[test]
    fn only_creates_updates_replaces_and_deletes_are_writes() {
        let delete = Request::Delete {
            path: "companies".to_owned(),
            record: erpcraft_ui_model::RecordTarget::Id(7),
            expect: None,
        };
        let read = Request::Read {
            path: "companies".to_owned(),
            record: erpcraft_ui_model::RecordTarget::Id(7),
        };
        assert_eq!(Kind::of(&delete), Kind::Write);
        assert_eq!(Kind::of(&read), Kind::Read);
        assert_eq!(Kind::of(&Request::SignOut), Kind::Read);
    }

    /// The two-factor screen's four changes.
    fn two_factor_changes() -> [Request; 4] {
        let code = || OneTimeCode("123456".to_owned());
        let proof = SetUpProof { user_name: None, current_password: Some("pw".to_owned()) };
        [
            Request::SetUpTwoFactor(proof),
            Request::ConfirmTwoFactor(TwoFactorConfirm { code: code(), setup_id: None }),
            Request::NewRecoveryCodes(code()),
            Request::TurnOffTwoFactor(code()),
        ]
    }

    #[test]
    fn the_two_factor_posts_are_changes_and_its_status_a_read() {
        for request in two_factor_changes() {
            assert_eq!(Kind::of(&request), Kind::Change, "{request:?}");
        }
        assert_eq!(Kind::of(&Request::TwoFactorStatus), Kind::Read);
    }

    #[test]
    fn a_change_whose_result_may_be_lost_is_not_known() {
        let unread_success =
            ClientError::Decode { status: 200, source: None, idempotency_key: None };
        let too_large = ClientError::BodyTooLarge { status: 200, limit: 1, idempotency_key: None };
        for cause in [api_error(503, ErrorCode::Unavailable), http(502), unread_success, too_large]
        {
            assert_eq!(call_failure(&cause, Kind::Change), Failure::OutcomeUnknown, "{cause:?}");
        }
    }

    #[test]
    fn a_refused_change_is_the_servers_refusal() {
        let refusals = [
            (401, ErrorCode::SecondFactorInvalid),
            (409, ErrorCode::Conflict),
            (429, ErrorCode::RateLimited),
        ];
        for (status, code) in refusals {
            assert_eq!(call_failure(&api_error(status, code), Kind::Change), refused(code));
        }
    }

    /// An error with a code this build does not know, with `status`.
    fn unknown_code(status: u16) -> ClientError {
        ClientError::UnknownCode {
            status,
            code: "SOMETHING_NEW".to_owned(),
            message: "A newer server refused this.".to_owned(),
            request_id: None,
            idempotency_key: None,
        }
    }

    #[test]
    fn a_refusal_with_an_unknown_code_is_shown_with_its_message() {
        let cause = unknown_code(409);
        let expected = Failure::RefusedUnknown("A newer server refused this.".to_owned());
        assert_eq!(sign_in_failure(&cause), expected);
        for kind in [Kind::Read, Kind::Write, Kind::Change] {
            assert_eq!(call_failure(&cause, kind), expected, "{kind:?}");
        }
    }

    #[test]
    fn a_refresh_refused_with_an_unknown_code_signs_out() {
        // The client cannot tell that such a refusal left the refresh token unspent, so the
        // session is over rather than kept on a token that may no longer work.
        assert_eq!(refresh_failure(&unknown_code(409)), Failure::SignedOut);
    }

    #[test]
    fn a_server_error_with_an_unknown_code_goes_by_its_status() {
        let cause = unknown_code(503);
        assert_eq!(sign_in_failure(&cause), Failure::Unreachable);
        assert_eq!(call_failure(&cause, Kind::Read), Failure::Unreachable);
        assert_eq!(call_failure(&cause, Kind::Write), Failure::OutcomeUnknown);
        assert_eq!(call_failure(&cause, Kind::Change), Failure::OutcomeUnknown);
    }

    #[test]
    fn only_a_set_up_refused_again_after_a_refresh_is_its_passwords_refusal() {
        let again = api_error(401, ErrorCode::Unauthenticated);
        let [set_up, confirm, ..] = two_factor_changes();
        assert_eq!(resent_failure(&again, &set_up), refused(ErrorCode::Unauthenticated));
        assert_eq!(resent_failure(&again, &confirm), Failure::SignedOut);
        let list = Request::List { path: "companies".to_owned(), cursor: None };
        assert_eq!(resent_failure(&again, &list), Failure::SignedOut);
        let failed = api_error(503, ErrorCode::Unavailable);
        assert_eq!(resent_failure(&failed, &set_up), Failure::OutcomeUnknown);
    }
}
