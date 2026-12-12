// SPDX-License-Identifier: AGPL-3.0-only
//! Who the feed speaks for, and what to do when the server asks it to authenticate again. A
//! feed belongs to the credentials it was made with: their lineage (`credentials.rs`), which a
//! refresh keeps and sign-in, sign-out or an API key replaces. Credentials of another lineage
//! are another session, perhaps another user or tenant, and close the feed: one user's
//! subscriptions never carry on in another's session.
//!
//! On `UNAUTHENTICATED` the feed sends the current credentials if they are newer than the ones
//! it last sent (another clone refreshed); if they are the same session's same token it
//! refreshes once, bound to the stamp of the credentials refused (one at a time across clones;
//! nothing is sent if a clone replaced or rotated them meanwhile); an API key cannot be
//! refreshed, nor can a session whose refresh did not satisfy the server.

use crate::credentials::{Bearer, Credentials, Stamp, Store};

/// The credentials the feed sends, and which ones they are.
#[derive(Debug, Clone)]
pub(crate) struct FeedAuth {
    /// The tenant and the token or key; its `Debug` shows the tenant only.
    pub(crate) bearer: Bearer,
    /// Which credentials these are.
    pub(crate) stamp: Stamp,
    /// Whether they are a session (which a refresh can renew) rather than an API key.
    pub(crate) is_session: bool,
}

impl FeedAuth {
    /// The credentials in `store` now, if any.
    pub(crate) fn current(store: &Store) -> Option<Self> {
        let credentials = store.credentials();
        let bearer = credentials.bearer()?;
        let is_session = matches!(credentials, Credentials::Session { .. });
        Some(Self { bearer, stamp: store.stamp(), is_session })
    }
}

/// The credentials a feed belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Origin {
    /// Their lineage.
    pub(crate) lineage: u64,
    /// Their tenant.
    pub(crate) tenant: String,
}

impl Origin {
    /// The origin of a feed made now from `store`; `None` without credentials.
    pub(crate) fn current(store: &Store) -> Option<Self> {
        let bearer = store.credentials().bearer()?;
        Some(Self { lineage: store.stamp().lineage, tenant: bearer.tenant })
    }

    /// Whether credentials stamped `stamp` are still this feed's.
    pub(crate) fn owns(&self, stamp: Stamp) -> bool {
        stamp.lineage == self.lineage
    }
}

/// What to do about authenticating.
#[derive(Debug)]
pub(crate) enum Plan {
    /// Send these credentials.
    Send(FeedAuth),
    /// Refresh the session these credentials (the ones refused) belong to, then plan again.
    Refresh(Stamp),
    /// Nothing will satisfy the server: an API key, or a session already refreshed.
    Fail,
    /// The credentials are gone or are another session's: close the feed.
    Changed,
}

/// What the feed does with `current` credentials, having last sent `last_sent` on this
/// connection (`None` on a new one) and refreshed since it was last ready if `refreshed`.
pub(crate) fn plan(
    origin: &Origin,
    (last_sent, refreshed): (Option<Stamp>, bool),
    current: Option<FeedAuth>,
) -> Plan {
    let Some(current) = current else { return Plan::Changed };
    if !origin.owns(current.stamp) || current.bearer.tenant != origin.tenant {
        return Plan::Changed;
    }
    if last_sent != Some(current.stamp) {
        return Plan::Send(current);
    }
    if !current.is_session || refreshed {
        return Plan::Fail;
    }
    Plan::Refresh(current.stamp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::tests::session;

    fn store_with(credentials: Credentials) -> Store {
        let mut store = Store::default();
        store.set(credentials);
        store
    }

    fn signed_in(tenant: &str) -> Credentials {
        Credentials::Session { tenant: tenant.to_owned(), session: session("1") }
    }

    #[test]
    fn a_new_connection_sends_the_current_credentials() {
        let store = store_with(signed_in("acme"));
        let origin = Origin::current(&store).unwrap();
        let Plan::Send(auth) = plan(&origin, (None, false), FeedAuth::current(&store)) else {
            panic!("a new connection must send its credentials");
        };
        assert_eq!(auth.bearer.token, "secret-access-1");
        assert_eq!(auth.bearer.tenant, "acme");
    }

    #[test]
    fn the_same_token_refused_is_refreshed_once_then_fails() {
        let store = store_with(signed_in("acme"));
        let origin = Origin::current(&store).unwrap();
        let sent = Some(store.stamp());
        let current = || FeedAuth::current(&store);
        let refresh = plan(&origin, (sent, false), current());
        assert!(matches!(refresh, Plan::Refresh(stamp) if Some(stamp) == sent), "{refresh:?}");
        assert!(matches!(plan(&origin, (sent, true), current()), Plan::Fail));
    }

    #[test]
    fn a_token_refreshed_by_another_clone_is_sent_without_refreshing() {
        let mut store = store_with(signed_in("acme"));
        let origin = Origin::current(&store).unwrap();
        let sent = Some(store.stamp());
        let ticket = store.refresh_ticket().unwrap();
        assert!(store.install_refreshed(&ticket, session("2")));
        let Plan::Send(auth) = plan(&origin, (sent, false), FeedAuth::current(&store)) else {
            panic!("the newer token must be sent");
        };
        assert_eq!(auth.bearer.token, "secret-access-2");
    }

    #[test]
    fn an_api_key_refused_fails_without_a_refresh() {
        let key = Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".to_owned() };
        let store = store_with(key);
        let origin = Origin::current(&store).unwrap();
        let sent = Some(store.stamp());
        assert!(matches!(plan(&origin, (sent, false), FeedAuth::current(&store)), Plan::Fail));
    }

    #[test]
    fn sign_out_or_another_sign_in_closes_the_feed() {
        let mut store = store_with(signed_in("acme"));
        let origin = Origin::current(&store).unwrap();
        store.set(signed_in("acme"));
        assert!(!origin.owns(store.stamp()));
        assert!(matches!(plan(&origin, (None, false), FeedAuth::current(&store)), Plan::Changed));
        store.set(Credentials::None);
        assert!(matches!(plan(&origin, (None, false), FeedAuth::current(&store)), Plan::Changed));
    }

    #[test]
    fn debug_never_shows_the_token() {
        let store = store_with(signed_in("acme"));
        let shown = format!("{:?}", FeedAuth::current(&store).unwrap());
        assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
    }
}
