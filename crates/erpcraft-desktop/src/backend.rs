// SPDX-License-Identifier: AGPL-3.0-only
//! The desktop's [`Backend`]: each request the screens ask for is one call of
//! `erpcraft-client`, run on the program's tokio runtime (reqwest's futures need it), and its
//! outcome handed back to GPUI's executor through a one-shot channel. The session lives in the
//! client, in memory: nothing is written to disk.
//!
//! A request refused because the access token expired is tried once more after a refresh;
//! the server checks the token before anything else, so the refused try did nothing.

use erpcraft_api::{ApiError, ErrorCode, ListQuery, SignInRequest};
use erpcraft_client::{Client, ClientError, RecordRef};
use erpcraft_ui::{Backend, Outcome, PendingOutcome};
use erpcraft_ui_model::{Answer, Failure, Request};
use futures_channel::oneshot;
use tokio::runtime::Handle;

/// What the user is told when a record's name cannot be put in a URL (empty, `.` or `..`).
const UNADDRESSABLE_NAME: &str = "This record cannot be opened by its name.";

/// Makes the screens' requests with `erpcraft-client` on a tokio runtime.
pub(crate) struct ClientBackend {
    client: Client,
    runtime: Handle,
}

impl ClientBackend {
    /// A backend calling the server through `client`, on `runtime`.
    pub(crate) fn new(client: Client, runtime: Handle) -> Self {
        Self { client, runtime }
    }
}

impl Backend for ClientBackend {
    fn run(&self, request: Request) -> PendingOutcome {
        let (sender, receiver) = oneshot::channel();
        let client = self.client.clone();
        let _detached = self.runtime.spawn(async move {
            let outcome = perform(&client, request).await;
            // The window may have closed meanwhile, and nobody waits for the outcome.
            let _unwanted = sender.send(outcome);
        });
        // The task ends only by sending, unless the runtime shut down under it.
        Box::pin(async move { receiver.await.unwrap_or(Err(Failure::Unreachable)) })
    }
}

/// Makes `request`; on an expired session, refreshes it and tries once more.
async fn perform(client: &Client, request: Request) -> Outcome {
    let signing_in = matches!(request, Request::SignIn(_));
    match call(client, &request).await {
        Err(error) if !signing_in && error.code() == Some(ErrorCode::Unauthenticated) => {
            if let Err(refused) = client.refresh().await {
                return Err(refresh_failure(&refused));
            }
            call(client, &request).await.map_err(|error| failure(&error, false))
        }
        outcome => outcome.map_err(|error| failure(&error, signing_in)),
    }
}

/// The client call for `request`.
async fn call(client: &Client, request: &Request) -> Result<Answer, ClientError> {
    match request {
        Request::SignIn(credentials) => {
            let body = SignInRequest {
                tenant: credentials.tenant.clone(),
                email: credentials.email.clone(),
                password: credentials.password.clone(),
            };
            client.sign_in(body).await.map(|_session| Answer::SignedIn)
        }
        Request::SignOut => Ok(sign_out(client).await),
        Request::RecordTypes => client.record_types().await.map(Answer::RecordTypes),
        Request::Describe { record_type } => {
            let description = client.record_type(record_type).await?;
            Ok(Answer::Described(Box::new(description)))
        }
        Request::List { path, cursor } => {
            let query = ListQuery { cursor: cursor.clone(), ..ListQuery::default() };
            let page = client.list(path, &query).await?;
            Ok(Answer::Page { records: page.records, cursor: page.cursor })
        }
        Request::Read { path, name } => {
            client.read(path, RecordRef::Name(name)).await.map(Answer::Record)
        }
        Request::Create { path, body } => {
            client.create(path, body).await.map(|written| Answer::Record(written.data))
        }
        Request::Update { path, name, changes } => {
            let written = client.update(path, RecordRef::Name(name), changes).await?;
            Ok(Answer::Record(written.data))
        }
        Request::Delete { path, name } => {
            client.delete(path, RecordRef::Name(name)).await.map(|_written| Answer::Done)
        }
        // A single record type's one record (the tenant's settings): read and replaced whole.
        Request::ReadSingle { path } => client.read_single(path).await.map(Answer::Record),
        Request::ReplaceSingle { path, body } => {
            client.replace_single(path, body).await.map(|written| Answer::Record(written.data))
        }
    }
}

/// Signs out. The client forgets the session here whatever the server says, so this always
/// ends in [`Answer::Done`]: a session the server did not end for certain (no answer, a
/// failure) stays valid there until it expires, and asking again later with
/// `Client::revoke` is not done yet (README, "Not yet").
async fn sign_out(client: &Client) -> Answer {
    let _signed_out_here_in_any_case = client.sign_out().await;
    Answer::Done
}

/// What the screens are told about a failed call. During sign-in a refusal is the form's (a
/// wrong password); afterwards a refused session means the user is signed out.
fn failure(cause: &ClientError, signing_in: bool) -> Failure {
    match cause {
        ClientError::Api { error, .. }
            if signing_in || error.code != ErrorCode::Unauthenticated =>
        {
            Failure::Refused(error.clone())
        }
        ClientError::Api { .. }
        | ClientError::NotSignedIn
        | ClientError::RefreshSpent
        | ClientError::CredentialsChanged => Failure::SignedOut,
        ClientError::InvalidPath(_) => {
            Failure::Refused(ApiError::new(ErrorCode::BadRequest, UNADDRESSABLE_NAME))
        }
        _ => Failure::Unreachable,
    }
}

/// What the screens are told when the refresh after an expired access token failed. Only a
/// session that is gone signs the user out (and drops what the screen holds): no session to
/// refresh, a refresh token a lost refresh may have spent, credentials replaced meanwhile, or
/// the server refusing the refresh token (`UNAUTHENTICATED`, or `FORBIDDEN` for a user who may
/// no longer sign in). A rate limit, a server failure or no connection may pass, so the screen
/// keeps its form: the server's error is shown, or the server is unreachable.
fn refresh_failure(cause: &ClientError) -> Failure {
    match cause {
        ClientError::NotSignedIn | ClientError::RefreshSpent | ClientError::CredentialsChanged => {
            Failure::SignedOut
        }
        ClientError::Api { error, .. }
            if matches!(error.code, ErrorCode::Unauthenticated | ErrorCode::Forbidden) =>
        {
            Failure::SignedOut
        }
        ClientError::Api { error, .. } => Failure::Refused(error.clone()),
        _ => Failure::Unreachable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_refused_for_a_gone_session_signs_out() {
        for code in [ErrorCode::Unauthenticated, ErrorCode::Forbidden] {
            assert_eq!(refresh_failure(&api_error(code)), Failure::SignedOut, "{code:?}");
        }
        for gone in
            [ClientError::NotSignedIn, ClientError::RefreshSpent, ClientError::CredentialsChanged]
        {
            assert_eq!(refresh_failure(&gone), Failure::SignedOut);
        }
    }

    #[test]
    fn a_refresh_that_may_pass_keeps_the_form() {
        assert_eq!(
            refresh_failure(&api_error(ErrorCode::RateLimited)),
            Failure::Refused(ApiError::new(ErrorCode::RateLimited, "Refused."))
        );
        assert_eq!(
            refresh_failure(&api_error(ErrorCode::Unavailable)),
            Failure::Refused(ApiError::new(ErrorCode::Unavailable, "Refused."))
        );
        let proxy = ClientError::Http { status: 502, request_id: None, idempotency_key: None };
        assert_eq!(refresh_failure(&proxy), Failure::Unreachable);
    }

    fn api_error(code: ErrorCode) -> ClientError {
        ClientError::Api {
            status: code.status(),
            error: ApiError::new(code, "Refused."),
            request_id: None,
            idempotency_key: None,
        }
    }

    #[test]
    fn a_refusal_from_the_server_is_shown() {
        let failed = failure(&api_error(ErrorCode::ValidationFailed), false);
        assert_eq!(
            failed,
            Failure::Refused(ApiError::new(ErrorCode::ValidationFailed, "Refused."))
        );
    }

    #[test]
    fn a_refused_session_signs_out_but_a_refused_sign_in_is_the_forms() {
        assert_eq!(failure(&api_error(ErrorCode::Unauthenticated), false), Failure::SignedOut);
        assert_eq!(
            failure(&api_error(ErrorCode::Unauthenticated), true),
            Failure::Refused(ApiError::new(ErrorCode::Unauthenticated, "Refused."))
        );
        assert_eq!(failure(&ClientError::NotSignedIn, false), Failure::SignedOut);
        assert_eq!(failure(&ClientError::RefreshSpent, false), Failure::SignedOut);
    }

    #[test]
    fn no_answer_is_unreachable() {
        let proxy = ClientError::Http { status: 502, request_id: None, idempotency_key: None };
        assert_eq!(failure(&proxy, false), Failure::Unreachable);
    }

    #[test]
    fn a_name_that_cannot_be_addressed_is_refused_locally() {
        let failed = failure(&ClientError::InvalidPath("..".to_owned()), false);
        assert_eq!(
            failed,
            Failure::Refused(ApiError::new(ErrorCode::BadRequest, UNADDRESSABLE_NAME))
        );
    }
}
