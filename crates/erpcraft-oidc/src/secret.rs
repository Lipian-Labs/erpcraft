// SPDX-License-Identifier: AGPL-3.0-only
//! The two secrets this crate holds: the application's [`ClientSecret`] and the [`IdToken`].
//! Both are wiped from memory when dropped and `Debug` shows neither.

use std::fmt;

use zeroize::Zeroizing;

/// The secret the provider gave the application when it was registered.
#[derive(Clone)]
pub struct ClientSecret(Zeroizing<String>);

impl ClientSecret {
    /// The secret `text`.
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The secret's text, to send to the provider only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ClientSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClientSecret(<redacted>)")
    }
}

/// An id token as the provider sent it: not checked yet.
pub(crate) struct IdToken(Zeroizing<String>);

impl IdToken {
    /// The token `text`.
    pub(crate) fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The token's text, to check.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for IdToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("IdToken(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_neither_secret() {
        let secret = ClientSecret::new("s3cret".to_owned());
        let token = IdToken::new("head.body.sig".to_owned());
        let shown = format!("{secret:?} {token:?}");
        assert_eq!(shown, "ClientSecret(<redacted>) IdToken(<redacted>)");
    }
}
