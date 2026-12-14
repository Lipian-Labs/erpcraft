// SPDX-License-Identifier: AGPL-3.0-only
//! What the client signs its requests with: nothing, a session from sign-in, or an API key. Both
//! kinds travel as `Authorization: Bearer …`, with the tenant's name beside them. Every `Debug`
//! here shows which kind it holds and the tenant, never a secret.
//!
//! [`Store`] keeps them with two counters. The generation changes with every change, a refresh's
//! rotation included, so a refresh installs its reply only if nothing changed the credentials
//! meanwhile. The lineage changes only when sign-in, sign-out or an API key replaces them, and a
//! rotation keeps it, so a refresh that waited its turn can tell a rotation of its own session
//! (whose pair it may use) from a different session (which it must not hand out as its own). A
//! session whose refresh token may have been spent by a refresh whose answer was lost is marked,
//! so no later refresh presents it again. An automatic refresh (the change feed's, after the
//! server refused its credentials) takes its ticket only while the store still holds the very
//! credentials refused, compared by their stamp ([`Store::refresh_ticket_for`]).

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
    /// The tenant's name as typed; the tenant header carries it percent-encoded.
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
    /// The lineage of the session.
    pub(crate) lineage: u64,
    /// The session's tenant.
    pub(crate) tenant: String,
    /// The refresh token to exchange.
    pub(crate) refresh_token: String,
}

/// Which credentials the store held at one moment, without the credentials themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// Changes with every change of the credentials, a refresh's rotation included.
    pub(crate) generation: u64,
    /// Changes only when sign-in, sign-out or an API key replaces the credentials.
    pub(crate) lineage: u64,
}

/// The credentials an automatic refresh was asked for are no longer the store's: another
/// refresh rotated them, or a sign-in, sign-out or API key replaced them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Superseded;

/// What a waiting refresh does once its turn comes.
#[derive(Debug)]
pub(crate) enum AfterWait {
    /// Nothing changed: exchange the ticket's refresh token.
    Proceed,
    /// Another refresh rotated this same session meanwhile: use its pair.
    Current(SessionResponse),
    /// The session is gone: signed out, replaced by an API key, or by another sign-in.
    Changed,
    /// The session's refresh token may have been spent by a refresh whose answer was lost.
    Spent,
}

/// The credentials, their generation and lineage, and whether the refresh token is spent.
#[derive(Debug, Default)]
pub(crate) struct Store {
    credentials: Credentials,
    generation: u64,
    lineage: u64,
    spent: bool,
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

    /// The generation and lineage the credentials have now: what the change feed compares to
    /// tell a refreshed token (same lineage) from another session (a new lineage).
    pub(crate) fn stamp(&self) -> Stamp {
        Stamp { generation: self.generation, lineage: self.lineage }
    }

    /// Replaces the credentials (sign-in, an API key, sign-out): a new generation and lineage.
    pub(crate) fn set(&mut self, credentials: Credentials) {
        self.rotate(credentials);
        self.lineage = self.lineage.wrapping_add(1);
    }

    /// Takes the credentials out, leaving none: a new generation and lineage.
    pub(crate) fn take(&mut self) -> Credentials {
        let taken = std::mem::take(&mut self.credentials);
        self.set(Credentials::None);
        taken
    }

    /// Installs `credentials` in the same lineage (a refresh's rotation): a new generation.
    fn rotate(&mut self, credentials: Credentials) {
        self.credentials = credentials;
        self.generation = self.generation.wrapping_add(1);
        self.spent = false;
    }

    /// What a refresh of the current session needs; `None` without a session.
    pub(crate) fn refresh_ticket(&self) -> Option<RefreshTicket> {
        match &self.credentials {
            Credentials::Session { tenant, session } => Some(RefreshTicket {
                generation: self.generation,
                lineage: self.lineage,
                tenant: tenant.clone(),
                refresh_token: session.refresh_token.clone(),
            }),
            Credentials::None | Credentials::ApiKey { .. } => None,
        }
    }

    /// What a refresh of the credentials stamped `refused` needs, taken only if the store still
    /// holds those: `Err(Superseded)` when anything replaced or rotated them since (the caller
    /// uses the current ones; nothing is sent), `Ok(None)` when they are no session. Checking the
    /// stamp and taking the ticket under one lock is what keeps an automatic refresh from
    /// presenting a successor's refresh token.
    pub(crate) fn refresh_ticket_for(
        &self,
        refused: Stamp,
    ) -> Result<Option<RefreshTicket>, Superseded> {
        if self.stamp() != refused {
            return Err(Superseded);
        }
        Ok(self.refresh_ticket())
    }

    /// What a refresh holding `ticket` does once its turn comes (refreshes run one at a time):
    /// go on if nothing changed while it waited and the token is not spent; use the pair of a
    /// rotation of the same session; else the session is not its own any more.
    pub(crate) fn after_wait(&self, ticket: &RefreshTicket) -> AfterWait {
        if self.lineage != ticket.lineage {
            return AfterWait::Changed;
        }
        if self.spent {
            return AfterWait::Spent;
        }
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
        self.rotate(Credentials::Session { tenant: ticket.tenant.clone(), session });
        true
    }

    /// Marks the refresh token of `ticket`'s session as possibly spent, if the credentials are
    /// still those of `ticket`; `false` (nothing changed) otherwise. The access token stays in
    /// use until it expires; refreshing needs a new sign-in.
    pub(crate) fn mark_spent(&mut self, ticket: &RefreshTicket) -> bool {
        if self.generation != ticket.generation {
            return false;
        }
        self.spent = true;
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
            .field("lineage", &self.lineage)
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
    fn a_waiter_whose_session_was_replaced_by_a_sign_in_gets_no_pair() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let waiting = store.refresh_ticket().unwrap();
        store.set(signed_in("other"));
        assert!(matches!(store.after_wait(&waiting), AfterWait::Changed));
        // A rotation of the new session does not make it the waiter's either.
        let other = store.refresh_ticket().unwrap();
        assert!(store.install_refreshed(&other, session("other-2")));
        assert!(matches!(store.after_wait(&waiting), AfterWait::Changed));
    }

    #[test]
    fn a_spent_refresh_token_is_never_presented_again() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let first = store.refresh_ticket().unwrap();
        let second = store.refresh_ticket().unwrap();
        assert!(store.mark_spent(&first));
        assert!(matches!(store.after_wait(&second), AfterWait::Spent));
        assert!(store.credentials().bearer().is_some(), "the access token stays usable");
        // A new sign-in starts clean.
        store.set(signed_in("2"));
        let fresh = store.refresh_ticket().unwrap();
        assert!(matches!(store.after_wait(&fresh), AfterWait::Proceed));
    }

    #[test]
    fn a_stale_refresh_marks_nothing_spent() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        let stale = store.refresh_ticket().unwrap();
        assert!(store.install_refreshed(&stale, session("2")));
        assert!(!store.mark_spent(&stale));
        let current = store.refresh_ticket().unwrap();
        assert!(matches!(store.after_wait(&current), AfterWait::Proceed));
    }

    #[test]
    fn a_refresh_for_the_refused_credentials_takes_their_ticket() {
        let mut store = Store::default();
        store.set(signed_in("1"));
        // The first credentials a store holds: generation 1 of lineage 1.
        let expected = RefreshTicket {
            generation: 1,
            lineage: 1,
            tenant: "acme".to_owned(),
            refresh_token: "secret-refresh-1".to_owned(),
        };
        let refused = Stamp { generation: 1, lineage: 1 };
        assert_eq!(store.refresh_ticket_for(refused), Ok(Some(expected)));
        let key = Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".to_owned() };
        store.set(key);
        assert_eq!(store.refresh_ticket_for(store.stamp()), Ok(None));
    }

    #[test]
    fn a_refresh_for_superseded_credentials_gets_no_ticket() {
        let rotated = |store: &mut Store| {
            let ticket = store.refresh_ticket().unwrap();
            assert!(store.install_refreshed(&ticket, session("2")));
        };
        let changes: [fn(&mut Store); 4] = [
            |store| store.set(signed_in("successor")),
            rotated,
            |store| store.set(Credentials::None),
            |store| store.set(Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".into() }),
        ];
        for change in changes {
            let mut store = Store::default();
            store.set(signed_in("1"));
            let refused = store.stamp();
            change(&mut store);
            assert_eq!(store.refresh_ticket_for(refused), Err(Superseded));
        }
    }

    #[test]
    fn an_unbound_refresh_after_a_new_sign_in_takes_the_successors_token() {
        // Why an automatic refresh carries the stamp: without it, a refresh asked for the
        // refused session's credentials would take whatever the store holds by then.
        let mut store = Store::default();
        store.set(signed_in("1"));
        let refused = store.stamp();
        store.set(signed_in("successor"));
        let unbound = store.refresh_ticket().map(|ticket| ticket.refresh_token);
        assert_eq!(unbound.as_deref(), Some("secret-refresh-successor"));
        assert_eq!(store.refresh_ticket_for(refused), Err(Superseded));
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
