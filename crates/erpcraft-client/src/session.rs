// SPDX-License-Identifier: AGPL-3.0-only
//! Sign-in, refresh, sign-out and revocation on [`Client`], and the credentials state its clones
//! share.
//!
//! - **One refresh at a time.** A refresh token works once: two clones refreshing together
//!   would send it twice, and erpcraft-auth revokes a session whose refresh token is reused.
//!   Refreshes wait their turn on an async mutex (`futures-util`'s, which needs no runtime and
//!   so works in a browser too), and a refresh whose session was refreshed while it waited uses
//!   that pair instead of exchanging again.
//! - **Generations.** Every change of the credentials starts a new generation; a refresh
//!   installs its reply only if the generation is still the one it started from, so a sign-in,
//!   sign-out or API key that came meanwhile wins.
//! - **Sign-out always signs out here.** The credentials are forgotten first; when the server
//!   was not reached or its answer was lost, the error carries a [`Revocation`] for
//!   [`Client::revoke`] to try again.

use std::fmt;
use std::sync::{Mutex, PoisonError};

use erpcraft_api::{RefreshRequest, SessionResponse, SignInRequest};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::credentials::{AfterWait, Bearer, Credentials, RefreshTicket, Store};
use crate::error::ClientError;
use crate::path::auth_path;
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
    /// keeps it. Clones refresh one at a time; one that waited while another refreshed returns
    /// that pair without asking the server.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without a session (an API key has none to refresh);
    /// [`ClientError::CredentialsChanged`] when a sign-out, sign-in or API key replaced the
    /// session meanwhile; [`ClientError::Api`] with `UNAUTHENTICATED` when the refresh token
    /// was used or expired.
    pub async fn refresh(&self) -> Result<SessionResponse, ClientError> {
        let state = self.session_state();
        let ticket = state.with(|store| store.refresh_ticket()).ok_or(ClientError::NotSignedIn)?;
        let _turn = state.refreshing.lock().await;
        match state.with(|store| store.after_wait(&ticket)) {
            AfterWait::Proceed => {}
            AfterWait::Current(session) => return Ok(session),
            AfterWait::Changed => return Err(ClientError::CredentialsChanged),
        }
        let session = self.exchange_refresh(&ticket).await?;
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
    /// [`ClientError::NotSignedIn`] without credentials; [`ClientError::SignOutIncomplete`] when
    /// the server was not reached or its answer was lost (retry with [`Client::revoke`]); the
    /// server's refusal otherwise.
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
    if error.server_unreached() {
        ClientError::SignOutIncomplete { revocation, source: Box::new(error) }
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::{ApiError, ErrorCode};

    use super::*;
    use crate::credentials::tests::session;

    fn revocation() -> Revocation {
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
    fn signing_out_forgets_the_credentials_even_without_a_server() {
        let client = Client::new("http://127.0.0.1:9").unwrap();
        let tenant = "acme".to_owned();
        let credentials = Credentials::Session { tenant, session: session("1") };
        client.session_state().with(|store| store.set(credentials));
        assert!(client.is_signed_in());
        let taken = client.session_state().with(Store::take);
        assert!(matches!(taken, Credentials::Session { .. }) && !client.is_signed_in());
    }
}
