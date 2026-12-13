// SPDX-License-Identifier: AGPL-3.0-only
//! Sign-in, refresh, sign-out and revocation on [`Client`], and the credentials state its clones
//! share.
//!
//! - **One refresh at a time.** A refresh token works once: two clones refreshing together
//!   would send it twice, and erpcraft-auth revokes a session whose refresh token is reused.
//!   Refreshes wait their turn on an async mutex (`futures-util`'s, which needs no runtime and
//!   so works in a browser too), and a refresh whose session was refreshed while it waited uses
//!   that pair instead of exchanging again.
//! - **Generations and lineages.** Every change of the credentials starts a new generation; a
//!   refresh installs its reply only if the generation is still the one it started from, so a
//!   sign-in, sign-out or API key that came meanwhile wins. A waiting refresh uses another's
//!   pair only when it rotated the same session (same lineage), never a new sign-in's.
//! - **An automatic refresh is bound to what was refused.** The change feed refreshes after the
//!   server refused its credentials, but a clone may sign in between that refusal and the
//!   refresh taking its ticket (two locks of the store, which a multi-threaded executor can
//!   interleave). [`Client::refresh_for`] takes the ticket only if the store's stamp is still
//!   the refused credentials', so it never rotates or spends a successor's refresh token; the
//!   public [`Client::refresh`] refreshes whatever session the store holds, as the application
//!   asked.
//! - **A lost refresh spends the token.** When a refresh may have reached the server but its
//!   answer did not arrive whole, the server may have rotated the token, and presenting it
//!   again would look like reuse; the session is marked before the next refresh's turn, and
//!   refreshing it gives [`ClientError::RefreshSpent`] without asking the server. The failing
//!   refresh's own error says so too: [`ClientError::refresh_token_spent`] is true for it.
//! - **A bound client refreshes only its own session.** The refresh of a
//!   [`crate::BoundClient`] takes its ticket only while the store holds its lineage, under the
//!   same lock, and fails with [`ClientError::SessionChanged`] once a sign-in, sign-out or API
//!   key replaced it.
//! - **Sign-out always signs out here.** The credentials are forgotten first; unless the server
//!   answered with a refusal, the error carries a [`Revocation`] for [`Client::revoke`] to try
//!   again.

use std::fmt;
use std::sync::{Mutex, PoisonError};

use erpcraft_api::{RefreshRequest, SessionResponse, SignInRequest};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::credentials::{AfterWait, Bearer, Credentials, RefreshTicket, Stamp, Store, Superseded};
use crate::error::ClientError;
use crate::path::auth_path;
use crate::transport::certainly_unsent;
use crate::wire::{Signature, decode, decode_empty};

/// The credentials every clone of a client shares, and the turn refreshes wait for.
#[derive(Debug)]
pub(crate) struct SessionState {
    /// The credentials and their generation; never held across an `await`.
    store: Mutex<Store>,
    /// Held by the one refresh under way.
    refreshing: futures_util::lock::Mutex<()>,
}

impl SessionState {
    /// No credentials yet.
    pub(crate) fn new() -> Self {
        let refreshing = futures_util::lock::Mutex::new(());
        Self { store: Mutex::new(Store::default()), refreshing }
    }

    /// Runs `change` on the store. A panic elsewhere while it was held leaves it whole: every
    /// change replaces the credentials and the generation together.
    pub(crate) fn with<R>(&self, change: impl FnOnce(&mut Store) -> R) -> R {
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut store)
    }
}

/// How an automatic refresh ([`Client::refresh_for`]) ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutoRefresh {
    /// The refused credentials were refreshed, by this call or by another that had the turn.
    Refreshed,
    /// The store holds other credentials than those refused: use them. Nothing was sent.
    Superseded,
}

/// What it takes to ask the server again to end a session that signing out could not reach.
/// Its `Debug` shows the tenant only: the token inside is a secret.
#[derive(Clone)]
pub struct Revocation {
    tenant: String,
    access_token: String,
}

impl Revocation {
    /// The tenant of the session to end.
    pub fn tenant(&self) -> &str {
        &self.tenant
    }
}

impl fmt::Debug for Revocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Revocation").field("tenant", &self.tenant).finish_non_exhaustive()
    }
}

impl Client {
    /// Signs in (`POST /api/v1/auth/sign-in`) and keeps the session and its tenant for the calls
    /// that follow. Returns the session, whose expiry times say when to [`Client::refresh`].
    ///
    /// # Errors
    /// [`ClientError::Api`] with `UNAUTHENTICATED` for a wrong email, password or tenant, and
    /// the other errors of any call.
    pub async fn sign_in(&self, request: SignInRequest) -> Result<SessionResponse, ClientError> {
        let body = to_json(&request)?;
        let call = self.call(Method::POST, &auth_path("sign-in"), (Signature::Anonymous, body));
        let session: SessionResponse = decode(self.exchange(call).await?)?.data;
        let credentials = Credentials::Session { tenant: request.tenant, session: session.clone() };
        self.session_state().with(|store| store.set(credentials));
        Ok(session)
    }

    /// Exchanges the session's refresh token for a new pair (`POST /api/v1/auth/refresh`) and
    /// keeps it. Clones refresh one at a time; one that waited while another refreshed the same
    /// session returns that pair without asking the server.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without a session (an API key has none to refresh);
    /// [`ClientError::CredentialsChanged`] when a sign-out, sign-in or API key replaced the
    /// session meanwhile; [`ClientError::RefreshSpent`] when an earlier refresh may have spent
    /// the token without its answer arriving; [`ClientError::Api`] with `UNAUTHENTICATED` when
    /// the refresh token was used or expired. [`ClientError::refresh_token_spent`] tells, for
    /// any of these, whether the session's refresh token may be presented again.
    pub async fn refresh(&self) -> Result<SessionResponse, ClientError> {
        let ticket = self.session_state().with(|store| {
            self.check_binding(store)?;
            store.refresh_ticket().ok_or(ClientError::NotSignedIn)
        })?;
        let refreshed = self.refresh_with(ticket).await;
        refreshed.map_err(|error| match error {
            ClientError::CredentialsChanged if self.is_bound() => ClientError::SessionChanged,
            other => other,
        })
    }

    /// An automatic refresh, after the server refused the credentials stamped `refused`: as
    /// [`Client::refresh`], but only while the store still holds those. When anything replaced
    /// or rotated them since (another clone's sign-in, sign-out, API key or refresh), nothing is
    /// sent and the answer is [`AutoRefresh::Superseded`]: the caller uses the current
    /// credentials. So a refresh asked for one session never rotates (nor, interrupted, spends)
    /// a successor's tokens.
    ///
    /// # Errors
    /// As [`Client::refresh`].
    pub(crate) async fn refresh_for(&self, refused: Stamp) -> Result<AutoRefresh, ClientError> {
        let taken = self.session_state().with(|store| store.refresh_ticket_for(refused));
        match taken {
            Err(Superseded) => Ok(AutoRefresh::Superseded),
            Ok(None) => Err(ClientError::NotSignedIn),
            Ok(Some(ticket)) => self.refresh_with(ticket).await.map(|_| AutoRefresh::Refreshed),
        }
    }

    /// Refreshes the session `ticket` was taken from, one refresh at a time across clones.
    async fn refresh_with(&self, ticket: RefreshTicket) -> Result<SessionResponse, ClientError> {
        let state = self.session_state();
        let _turn = state.refreshing.lock().await;
        match state.with(|store| store.after_wait(&ticket)) {
            AfterWait::Proceed => {}
            AfterWait::Current(session) => return Ok(session),
            AfterWait::Changed => return Err(ClientError::CredentialsChanged),
            AfterWait::Spent => return Err(ClientError::RefreshSpent),
        }
        // Declared after the turn, so it is dropped (and marks the token) before the turn is
        // released: no waiter presents a token this refresh may have spent, also when the
        // caller drops this future while the exchange is under way.
        let mut spent_unless_settled =
            SpentUnlessSettled { state, ticket: &ticket, settled: false };
        let session = match self.exchange_refresh(&ticket).await {
            Ok(session) => session,
            Err(error) => {
                spent_unless_settled.settled = !may_have_rotated(&error);
                return Err(error);
            }
        };
        spent_unless_settled.settled = true;
        if state.with(|store| store.install_refreshed(&ticket, session.clone())) {
            Ok(session)
        } else {
            Err(ClientError::CredentialsChanged)
        }
    }

    /// Signs out: forgets the credentials here in every case, then asks the server to end the
    /// session (`POST /api/v1/auth/sign-out`). With an API key, only forgets it: a key is
    /// revoked where it was made.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without credentials; the server's refusal (an API error with
    /// a client status other than `429`); else [`ClientError::SignOutIncomplete`] (retry with
    /// [`Client::revoke`]), whether the request was not sent, not answered or answered with a
    /// failure.
    pub async fn sign_out(&self) -> Result<(), ClientError> {
        let credentials = self.session_state().with(Store::take);
        let bearer = credentials.bearer().ok_or(ClientError::NotSignedIn)?;
        if matches!(credentials, Credentials::ApiKey { .. }) {
            return Ok(());
        }
        let revocation = Revocation { tenant: bearer.tenant, access_token: bearer.token };
        match self.revoke(&revocation).await {
            Err(error) => Err(sign_out_error(error, revocation)),
            Ok(()) => Ok(()),
        }
    }

    /// Asks the server again to end the session `revocation` names (`POST
    /// /api/v1/auth/sign-out`), after [`ClientError::SignOutIncomplete`].
    ///
    /// # Errors
    /// The errors of any call; `UNAUTHENTICATED` once the session has ended or expired, which
    /// means there is nothing left to revoke.
    pub async fn revoke(&self, revocation: &Revocation) -> Result<(), ClientError> {
        let bearer =
            Bearer { tenant: revocation.tenant.clone(), token: revocation.access_token.clone() };
        let call =
            self.call(Method::POST, &auth_path("sign-out"), (Signature::Bearer(bearer), None));
        decode_empty(self.exchange(call).await?).map(|_| ())
    }

    /// The refresh call for `ticket`.
    async fn exchange_refresh(
        &self,
        ticket: &RefreshTicket,
    ) -> Result<SessionResponse, ClientError> {
        let body = to_json(&RefreshRequest { refresh_token: ticket.refresh_token.clone() })?;
        let signature = Signature::Tenant(ticket.tenant.clone());
        let call = self.call(Method::POST, &auth_path("refresh"), (signature, body));
        Ok(decode(self.exchange(call).await?)?.data)
    }
}

/// The error of a sign-out whose server call failed: [`ClientError::SignOutIncomplete`] with
/// `revocation` when the server may not have ended the session, else the server's refusal.
fn sign_out_error(error: ClientError, revocation: Revocation) -> ClientError {
    if error.server_refused() {
        error
    } else {
        ClientError::SignOutIncomplete { revocation, source: Box::new(error) }
    }
}

/// Marks a refresh's token as possibly spent when dropped, unless the refresh settled: its
/// pair was received, or its failure certainly rotated nothing. Covers a future dropped while
/// the exchange was under way, whose request the server may already have answered.
struct SpentUnlessSettled<'a> {
    state: &'a SessionState,
    ticket: &'a RefreshTicket,
    settled: bool,
}

impl Drop for SpentUnlessSettled<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.state.with(|store| store.mark_spent(self.ticket));
        }
    }
}

/// Whether a failed refresh may have reached the server and rotated the token, so the stored
/// refresh token may be spent. Conservative: only a failure that certainly sent nothing (the
/// body could not be written, the request could not be built or, natively, no connection was
/// made) or the server's own refusal (a client status: it rotated nothing) leaves it usable.
fn may_have_rotated(error: &ClientError) -> bool {
    const SERVER_ERRORS: u16 = 500;
    match error {
        ClientError::Transport { source, .. } => !certainly_unsent(source),
        ClientError::Api { status, .. } => *status >= SERVER_ERRORS,
        ClientError::Convert { idempotency_key: None, .. } | ClientError::InvalidPath(_) => false,
        _ => true,
    }
}

impl ClientError {
    /// For an error of [`Client::refresh`]: whether the session's refresh token may have been
    /// spent, so the client will not present it again ([`ClientError::RefreshSpent`] from then
    /// on) and only a new sign-in gives a new session. True for [`ClientError::RefreshSpent`]
    /// and for a refresh that may have reached the server without its answer arriving whole (no
    /// answer, a body cut short, unread or too large, a `5xx`). False when the token was
    /// certainly not presented (nothing could be sent, no session, the credentials replaced
    /// meanwhile) or the server refused it with a client status, rotating nothing: the server's
    /// code then says whether the token is still good (`UNAUTHENTICATED`: used or expired).
    /// For an error of any other call it says nothing of the refresh token.
    pub fn refresh_token_spent(&self) -> bool {
        match self {
            Self::RefreshSpent => true,
            Self::NotSignedIn | Self::CredentialsChanged | Self::SessionChanged => false,
            other => may_have_rotated(other),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use erpcraft_api::{ApiError, ErrorCode};

    use super::*;
    use crate::credentials::tests::session;

    fn signed_in_state() -> (SessionState, RefreshTicket) {
        let state = SessionState::new();
        let credentials = Credentials::Session { tenant: "acme".to_owned(), session: session("1") };
        state.with(|store| store.set(credentials));
        let ticket = state.with(|store| store.refresh_ticket()).unwrap();
        (state, ticket)
    }

    #[test]
    fn a_refresh_dropped_before_it_settled_leaves_its_token_spent() {
        let (state, ticket) = signed_in_state();
        drop(SpentUnlessSettled { state: &state, ticket: &ticket, settled: false });
        assert!(matches!(state.with(|store| store.after_wait(&ticket)), AfterWait::Spent));
    }

    #[test]
    fn a_refresh_that_settled_leaves_its_token_usable() {
        let (state, ticket) = signed_in_state();
        drop(SpentUnlessSettled { state: &state, ticket: &ticket, settled: true });
        assert!(matches!(state.with(|store| store.after_wait(&ticket)), AfterWait::Proceed));
    }

    pub(crate) fn revocation() -> Revocation {
        Revocation { tenant: "acme".to_owned(), access_token: "secret-access".to_owned() }
    }

    #[test]
    fn a_lost_sign_out_carries_its_revocation_without_showing_the_token() {
        let lost = ClientError::Http { status: 502, request_id: None, idempotency_key: None };
        let error = sign_out_error(lost, revocation());
        let ClientError::SignOutIncomplete { revocation, .. } = &error else {
            panic!("{error:?}");
        };
        assert_eq!(revocation.tenant(), "acme");
        let shown = format!("{error:?}");
        assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
    }

    #[test]
    fn a_refused_sign_out_is_the_server_answer() {
        let refused = ClientError::Api {
            status: 401,
            error: ApiError::new(ErrorCode::Unauthenticated, "Sign in again."),
            request_id: None,
            idempotency_key: None,
        };
        let error = sign_out_error(refused, revocation());
        assert_eq!(error.code(), Some(ErrorCode::Unauthenticated));
    }

    #[test]
    fn a_sign_out_that_failed_before_sending_keeps_its_revocation() {
        let unsent = ClientError::InvalidPath("sign-out".to_owned());
        let error = sign_out_error(unsent, revocation());
        assert!(matches!(error, ClientError::SignOutIncomplete { .. }), "{error:?}");
    }

    #[test]
    fn a_refresh_whose_answer_may_be_lost_counts_as_rotated() {
        let lost = [
            ClientError::Http { status: 502, request_id: None, idempotency_key: None },
            ClientError::BodyTooLarge { status: 200, limit: 1, idempotency_key: None },
            ClientError::Decode { status: 200, source: None, idempotency_key: None },
            unauthenticated(500),
        ];
        for error in lost {
            assert!(may_have_rotated(&error), "{error:?}");
            assert!(error.refresh_token_spent(), "{error:?}");
        }
        assert!(ClientError::RefreshSpent.refresh_token_spent());
    }

    #[test]
    fn a_refresh_refused_or_never_sent_leaves_the_token_usable() {
        let unbuilt = reqwest::Client::new().get("not a url").build().unwrap_err();
        assert!(certainly_unsent(&unbuilt));
        let unsent = ClientError::Transport { source: unbuilt, idempotency_key: None };
        assert!(!may_have_rotated(&unsent));
        assert!(!may_have_rotated(&unauthenticated(401)));
        let usable = [
            unsent,
            unauthenticated(401),
            ClientError::NotSignedIn,
            ClientError::CredentialsChanged,
            ClientError::SessionChanged,
        ];
        for error in usable {
            assert!(!error.refresh_token_spent(), "{error:?}");
        }
    }

    fn unauthenticated(status: u16) -> ClientError {
        ClientError::Api {
            status,
            error: ApiError::new(ErrorCode::Unauthenticated, "Sign in again."),
            request_id: None,
            idempotency_key: None,
        }
    }

    #[test]
    fn signing_out_forgets_the_credentials_even_without_a_server() {
        // Nothing is sent: only the store is changed.
        let client = Client::new("https://erp.example").unwrap();
        let tenant = "acme".to_owned();
        let credentials = Credentials::Session { tenant, session: session("1") };
        client.session_state().with(|store| store.set(credentials));
        assert!(client.is_signed_in());
        let taken = client.session_state().with(Store::take);
        assert!(matches!(taken, Credentials::Session { .. }) && !client.is_signed_in());
    }
}

#[cfg(test)]
#[path = "refresh_tests.rs"]
mod refresh_tests;
