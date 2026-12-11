// SPDX-License-Identifier: AGPL-3.0-only
//! What the client signs its requests with: nothing, a session's tokens from sign-in, or an API
//! key. Both kinds travel as `Authorization: Bearer …`, with the tenant's name beside them. Its
//! `Debug` shows which kind it holds and the tenant, never a secret.

use std::fmt;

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
        /// Sent as the bearer token.
        access_token: String,
        /// Exchanged once for a new pair.
        refresh_token: String,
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
            Self::Session { tenant, access_token, .. } => {
                Some(Bearer { tenant: tenant.clone(), token: access_token.clone() })
            }
            Self::ApiKey { tenant, key } => {
                Some(Bearer { tenant: tenant.clone(), token: key.clone() })
            }
        }
    }

    /// The tenant and refresh token of a session, if the client has one.
    pub(crate) fn refresh(&self) -> Option<(String, String)> {
        match self {
            Self::Session { tenant, refresh_token, .. } => {
                Some((tenant.clone(), refresh_token.clone()))
            }
            Self::None | Self::ApiKey { .. } => None,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_the_tenant_and_no_secret() {
        let session = Credentials::Session {
            tenant: "acme".to_owned(),
            access_token: "secret-access".to_owned(),
            refresh_token: "secret-refresh".to_owned(),
        };
        let shown = format!("{session:?} {:?}", session.bearer());
        assert!(shown.contains("acme") && !shown.contains("secret"), "{shown}");
        assert_eq!(session.refresh(), Some(("acme".to_owned(), "secret-refresh".to_owned())));
        let key = Credentials::ApiKey { tenant: "acme".to_owned(), key: "k".to_owned() };
        assert_eq!(key.bearer().map(|bearer| bearer.token), Some("k".to_owned()));
        assert_eq!(key.refresh(), None);
        assert_eq!(Credentials::None.bearer(), None);
    }
}
