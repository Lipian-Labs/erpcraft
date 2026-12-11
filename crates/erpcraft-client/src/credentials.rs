// SPDX-License-Identifier: AGPL-3.0-only
//! What the client signs its requests with: nothing, a session from sign-in, or an API key. Both
//! kinds travel as `Authorization: Bearer …`, with the tenant's name beside them. Every `Debug`
//! here shows which kind it holds and the tenant, never a secret.
//!
//! [`Store`] keeps them with a generation, bumped by every change, so a refresh that started
//! for one session installs its reply only if nothing changed the credentials meanwhile.

use std::fmt;

use erpcraft_api::SessionResponse;

/// The client's credentials.
#[derive(Clone, Default)]
pub(crate) enum Credentials {
    /// Not signed in.
    #[default]
    None,
    /// A session from sign-in (or its last refresh).
    Session {
        /// The tenant named at sign-in.
        tenant: String,
        /// The tokens and their expiry times.
        session: SessionResponse,
    },
    /// An API key, sent as the bearer token.
    ApiKey {
        /// The tenant the key belongs to.
        tenant: String,
        /// The key.
        key: String,
    },
}

/// The bearer token and the tenant of one request.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Bearer {
    /// The tenant's name, for the tenant header.
    pub(crate) tenant: String,
    /// The access token or API key.
    pub(crate) token: String,
}

impl Credentials {
    /// What a signed request carries, if the client has credentials.
    pub(crate) fn bearer(&self) -> Option<Bearer> {
        match self {
            Self::None => None,
            Self::Session { tenant, session } => {
                Some(Bearer { tenant: tenant.clone(), token: session.access_token.clone() })
            }
            Self::ApiKey { tenant, key } => {
                Some(Bearer { tenant: tenant.clone(), token: key.clone() })
            }
        }
    }

    /// The session, if the credentials are one.
    pub(crate) fn session(&self) -> Option<&SessionResponse> {
        match self {
            Self::Session { session, .. } => Some(session),
            Self::None | Self::ApiKey { .. } => None,
        }
    }
}

/// What a refresh needs, taken from the credentials at one generation.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RefreshTicket {
    /// The generation the credentials had.
    pub(crate) generation: u64,
    /// The session's tenant.
    pub(crate) tenant: String,
    /// The refresh token to exchange.
    pub(crate) refresh_token: String,
}

/// What a waiting refresh does once its turn comes.
#[derive(Debug)]
pub(crate) enum AfterWait {
    /// Nothing changed: exchange the ticket's refresh token.
    Proceed,
    /// Another refresh or a sign-in installed this session meanwhile: use it.
    Current(SessionResponse),
    /// The session is gone (signed out, or replaced by an API key).
    Changed,
}

/// The credentials and their generation.
#[derive(Debug, Default)]
pub(crate) struct Store {
    credentials: Credentials,
    generation: u64,
}

impl Store {
    /// The credentials as they are now.
    pub(crate) fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// The current generation (read by the tests).
    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Replaces the credentials (sign-in, an API key, sign-out), starting a new generation.
    pub(crate) fn set(&mut self, credentials: Credentials) {
        self.credentials = credentials;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Takes the credentials out, leaving none, starting a new generation.
    pub(crate) fn take(&mut self) -> Credentials {
        let taken = std::mem::take(&mut self.credentials);
        self.generation = self.generation.wrapping_add(1);
        taken
    }

    /// What a refresh of the current session needs; `None` without a session.
    pub(crate) fn refresh_ticket(&self) -> Option<RefreshTicket> {
        match &self.credentials {
            Credentials::Session { tenant, session } => Some(RefreshTicket {
                generation: self.generation,
                tenant: tenant.clone(),
                refresh_token: session.refresh_token.clone(),
            }),
            Credentials::None | Credentials::ApiKey { .. } => None,
        }
    }

    /// What a refresh holding `ticket` does once its turn comes (refreshes run one at a time):
    /// go on if nothing changed while it waited; else use the session another refresh (or a
    /// sign-in) installed, rather than send a refresh token that was already spent.
    pub(crate) fn after_wait(&self, ticket: &RefreshTicket) -> AfterWait {
        if self.generation == ticket.generation {
            return AfterWait::Proceed;
        }
        match self.credentials.session() {
            Some(session) => AfterWait::Current(session.clone()),
            None => AfterWait::Changed,
        }
    }

    /// Installs a refreshed session if the credentials are still those of `ticket`; `false`
    /// (and nothing changed) when sign-in, sign-out, an API key or another refresh came first.
    pub(crate) fn install_refreshed(
        &mut self,
        ticket: &RefreshTicket,
        session: SessionResponse,
    ) -> bool {
        if self.generation != ticket.generation {
            return false;
        }
        self.set(Credentials::Session { tenant: ticket.tenant.clone(), session });
        true
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => formatter.write_str("None"),
            Self::Session { tenant, .. } => {
                formatter.debug_struct("Session").field("tenant", tenant).finish_non_exhaustive()
            }
            Self::ApiKey { tenant, .. } => {
                formatter.debug_struct("ApiKey").field("tenant", tenant).finish_non_exhaustive()
            }
        }
    }
}

impl fmt::Debug for Bearer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Bearer").field("tenant", &self.tenant).finish_non_exhaustive()
    }
}

impl fmt::Debug for RefreshTicket {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RefreshTicket")
            .field("generation", &self.generation)
            .field("tenant", &self.tenant)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A session whose tokens end in `suffix`.
    pub(crate) fn session(suffix: &str) -> SessionResponse {
        SessionResponse {
            access_token: format!("secret-access-{suffix}"),
            access_expires_at: "2026-12-11T10:00:00Z".to_owned(),
            refresh_token: format!("secret-refresh-{suffix}"),
            refresh_expires_at: "2026-12-18T10:00:00Z".to_owned(),
        }
    }

    fn signed_in(suffix: &str) -> Credentials {
        Credentials::Session { tenant: "acme".to_owned(), session: session(suffix) }
    }

    #[test]
    fn debug_shows_the_tenant_and_no_secret() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let ticket = store.refresh_ticket().unwrap();
        let shown = format!("{store:?} {:?} {ticket:?}", store.credentials().bearer());
        assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
        let key = Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".to_owned() };
        assert_eq!(key.bearer().map(|bearer| bearer.token), Some("k".to_owned()));
        assert!(Credentials::None.bearer().is_none());
    }

    #[test]
    fn a_refresh_installs_its_pair_only_if_nothing_changed_meanwhile() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let ticket = store.refresh_ticket().unwrap();
        assert_eq!(ticket.refresh_token, "secret-refresh-1");
        assert!(store.install_refreshed(&ticket, session("2")));
        let access = store.credentials().session().map(|session| session.access_token.clone());
        assert_eq!(access.as_deref(), Some("secret-access-2"));
        // The same ticket again (a second refresh of the old session) installs nothing.
        assert!(!store.install_refreshed(&ticket, session("3")));
        assert_eq!(store.refresh_ticket().unwrap().refresh_token, "secret-refresh-2");
    }

    #[test]
    fn a_second_refresh_waiting_its_turn_uses_the_first_ones_pair() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let first = store.refresh_ticket().unwrap();
        let second = store.refresh_ticket().unwrap();
        assert!(matches!(store.after_wait(&first), AfterWait::Proceed));
        assert!(store.install_refreshed(&first, session("2")));
        let AfterWait::Current(current) = store.after_wait(&second) else {
            panic!("the second refresh must not exchange the spent token again");
        };
        assert_eq!(current.refresh_token, "secret-refresh-2");
        store.set(Credentials::None);
        assert!(matches!(store.after_wait(&second), AfterWait::Changed));
    }

    #[test]
    fn sign_out_sign_in_or_an_api_key_during_a_refresh_win() {
        for change in [
            Credentials::None,
            signed_in("other"),
            Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".to_owned() },
        ] {
            let mut store = Store::default();
            store.set(signed_in("1"));
            let ticket = store.refresh_ticket().unwrap();
            store.set(change);
            let before = store.generation();
            assert!(!store.install_refreshed(&ticket, session("2")));
            assert_eq!(store.generation(), before);
            let installed = store.credentials().session().map(|session| &session.access_token);
            assert_ne!(installed.map(String::as_str), Some("secret-access-2"));
        }
        let mut store = Store::default();
        store.set(signed_in("1"));
        let ticket = store.refresh_ticket().unwrap();
        assert!(matches!(store.take(), Credentials::Session { .. }));
        assert!(!store.install_refreshed(&ticket, session("2")));
        assert!(store.refresh_ticket().is_none());
    }
}
