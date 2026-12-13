// SPDX-License-Identifier: AGPL-3.0-only
//! The desktop's [`Backend`]: each request the screens ask for is one call of
//! `erpcraft-client`, run on the program's tokio runtime (reqwest's futures need it), and its
//! outcome handed back to GPUI's executor through a one-shot channel. The session lives in the
//! client, in memory: nothing is written to disk.
//!
//! A request refused because the access token expired is tried once more after a refresh;
//! the server checks the token before anything else, so the refused try did nothing.
//!
//! Every request is sent only under the session it was asked for under. The backend counts
//! the sign-ins and sign-outs it starts (a session generation, moved on in [`Backend::run`]
//! before the request's task starts), and the task checks the count before the first send,
//! before a refresh and again before the second send. Once the count has moved, the request
//! sends nothing more and ends in [`Failure::SignedOut`], which the model drops as a late
//! answer. Otherwise a request asked for as one tenant whose task runs, or is refused, after a
//! sign-out and a sign-in as another would be sent, refreshed and sent again as the other.
//! A sign-out overtaken this way is not sent either (it would end the next session), so the
//! session it was for stays valid on the server until it expires.
//!
//! What remains: the client reads its credentials only when it sends. A sign-out or sign-in
//! that starts between a check and that read still has the request sent or refreshed under
//! the session that follows. Closing that needs the client to bind a call to one session
//! (issue #72); its public surface does not let a caller do that yet.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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
    /// The session generation: moves on (wrapping) each time a sign-in or sign-out starts.
    sessions: Arc<AtomicU64>,
}

impl ClientBackend {
    /// A backend calling the server through `client`, on `runtime`.
    pub(crate) fn new(client: Client, runtime: Handle) -> Self {
        Self { client, runtime, sessions: Arc::new(AtomicU64::new(0)) }
    }
}

impl Backend for ClientBackend {
    fn run(&self, request: Request) -> PendingOutcome {
        if matches!(request, Request::SignIn(_) | Request::SignOut) {
            // Before the task starts, so every request run after this one sees the new count.
            self.sessions.fetch_add(1, Ordering::SeqCst);
        }
        let attempt = Attempt {
            client: self.client.clone(),
            started: self.sessions.load(Ordering::SeqCst),
            sessions: Arc::clone(&self.sessions),
        };
        let (sender, receiver) = oneshot::channel();
        let _detached = self.runtime.spawn(async move {
            let outcome = attempt.perform(request).await;
            // The window may have closed meanwhile, and nobody waits for the outcome.
            let _unwanted = sender.send(outcome);
        });
        // The task ends only by sending, unless the runtime shut down under it.
        Box::pin(async move { receiver.await.unwrap_or(Err(Failure::Unreachable)) })
    }
}

/// One request on its way: the client, and the session generation it started under.
struct Attempt {
    client: Client,
    started: u64,
    sessions: Arc<AtomicU64>,
}

impl Attempt {
    /// Makes `request`; on an expired session, refreshes it and tries once more. Each step only
    /// while no sign-in or sign-out has started since `run` (the module's docs say what window
    /// remains).
    async fn perform(&self, request: Request) -> Outcome {
        if superseded(self.started, self.now()) {
            return Err(Failure::SignedOut);
        }
        let refusal = match call(&self.client, &request).await {
            Ok(answer) => return Ok(answer),
            Err(error) if matches!(request, Request::SignIn(_)) => {
                return Err(failure(&error, true));
            }
            Err(error) => error,
        };
        if let Next::Fail(failed) = self.after(&refusal) {
            return Err(failed);
        }
        if let Err(refused) = self.client.refresh().await {
            return Err(refresh_failure(&refused));
        }
        // Again: a sign-out or sign-in may have started while the refresh was out.
        if let Next::Fail(failed) = self.after(&refusal) {
            return Err(failed);
        }
        call(&self.client, &request).await.map_err(|error| failure(&error, false))
    }

    /// What follows `refusal`, with the session generation as it is now.
    fn after(&self, refusal: &ClientError) -> Next {
        after_refusal(self.started, self.now(), refusal)
    }

    /// The session generation now.
    fn now(&self) -> u64 {
        self.sessions.load(Ordering::SeqCst)
    }
}

/// Whether a sign-in or sign-out has started since a request asked for under session
/// generation `started`, the generation being `now`; such a request sends nothing more.
fn superseded(started: u64, now: u64) -> bool {
    started != now
}

/// What follows a refused request other than a sign-in.
#[derive(Debug, PartialEq)]
enum Next {
    /// Refresh the session (or, after the refresh, send the request again).
    Renew,
    /// Stop with this failure.
    Fail(Failure),
}

/// What follows `refusal` of a request (not a sign-in) that started under session generation
/// `started`, the generation being `now`. Only an expired access token is renewed, and only
/// under the session the request started under: once a sign-in or sign-out has started, the
/// request ends in [`Failure::SignedOut`] whatever session the client holds by then.
fn after_refusal(started: u64, now: u64, refusal: &ClientError) -> Next {
    if refusal.code() != Some(ErrorCode::Unauthenticated) {
        return Next::Fail(failure(refusal, false));
    }
    if superseded(started, now) {
        return Next::Fail(Failure::SignedOut);
    }
    Next::Renew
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
#[path = "backend_loopback_tests.rs"]
mod loopback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_superseded_once_a_sign_in_or_sign_out_has_started() {
        assert!(!superseded(0, 0));
        assert!(!superseded(4, 4));
        assert!(superseded(0, 1));
        assert!(superseded(3, 5));
        // The count wraps; a wrapped count has still moved.
        assert!(superseded(u64::MAX, 0));
    }

    #[test]
    fn an_expired_token_is_renewed_under_the_same_session() {
        let refusal = api_error(ErrorCode::Unauthenticated);
        assert_eq!(after_refusal(0, 0, &refusal), Next::Renew);
        assert_eq!(after_refusal(7, 7, &refusal), Next::Renew);
    }

    #[test]
    fn an_expired_token_after_a_sign_in_or_sign_out_signs_out_without_renewing() {
        let refusal = api_error(ErrorCode::Unauthenticated);
        assert_eq!(after_refusal(0, 1, &refusal), Next::Fail(Failure::SignedOut));
        assert_eq!(after_refusal(3, 5, &refusal), Next::Fail(Failure::SignedOut));
        // The count wraps; a wrapped count has still moved.
        assert_eq!(after_refusal(u64::MAX, 0, &refusal), Next::Fail(Failure::SignedOut));
    }

    #[test]
    fn any_other_refusal_stands_whatever_the_session() {
        let refused =
            Next::Fail(Failure::Refused(ApiError::new(ErrorCode::ValidationFailed, "Refused.")));
        let refusal = api_error(ErrorCode::ValidationFailed);
        assert_eq!(after_refusal(0, 0, &refusal), refused);
        assert_eq!(after_refusal(0, 1, &refusal), refused);
        assert_eq!(after_refusal(0, 0, &ClientError::NotSignedIn), Next::Fail(Failure::SignedOut));
    }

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
