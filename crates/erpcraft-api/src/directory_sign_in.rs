// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in through an organisation's LDAP directory (#103): the person types their directory
//! user name and password into the client's own sign-in screen, and the client sends them to
//! [`DIRECTORY_SIGN_IN_PATH`] with the tenant's name. The answer is a [`crate::SessionResponse`],
//! as for a password sign-in, or an error:
//!
//! | Status | Code | When |
//! |---|---|---|
//! | 401 | `UNAUTHENTICATED` | any refusal, an unknown tenant, a disabled user, read alike |
//! | 401 | `SECOND_FACTOR_REQUIRED` | the password was right, the person has two-factor sign-in on, and no `code` came |
//! | 401 | `SECOND_FACTOR_INVALID` | the password was right and the `code` was wrong, used or too old |
//! | 403 | `FORBIDDEN` | the password was right, but no ERPCraft user goes with the account |
//! | 404 | `NOT_FOUND` | the tenant has no directory |
//! | 429 | `RATE_LIMITED` | over a limit, as a password sign-in |
//! | 503 | `UNAVAILABLE` | the directory can't be reached or is set up wrongly, or an app's code can't be checked on this server |
//!
//! A client learns that a tenant signs in through a directory from [`crate::SignInMethods`]: its
//! provider's [`SignInProviderKind`] is `directory`.

use serde::{Deserialize, Serialize};

/// Signs in through the tenant's directory: `POST` with [`DirectorySignInRequest`], answered with
/// [`crate::SessionResponse`].
pub const DIRECTORY_SIGN_IN_PATH: &str = "/api/v1/auth/directory/sign-in";

/// What a client sends to sign in through the tenant's directory.
#[derive(Clone, Serialize, Deserialize)]
pub struct DirectorySignInRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The directory user name as typed: `ana`, `ACME\ana` or `ana@acme.example`.
    pub user_name: String,
    /// The directory password as typed.
    pub password: String,
    /// A second factor's code, as [`crate::SignInRequest::code`]: for a person who has two-factor
    /// sign-in on, left out otherwise and by older clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

// It holds a password.
crate::session::redacted_debug!(DirectorySignInRequest);

/// How a tenant's provider is used: what the sign-in form offers for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInProviderKind {
    /// An OpenID Connect provider, signed in at in the system browser ("Sign in with <label>").
    /// What a server from before directories answers, since it names no kind.
    #[default]
    Browser,
    /// An LDAP directory: the form asks for the directory user name and password and sends them to
    /// [`DIRECTORY_SIGN_IN_PATH`].
    Directory,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_no_secret() {
        let request = DirectorySignInRequest {
            tenant: "acme".to_owned(),
            user_name: "secret-name".to_owned(),
            password: "secret-password".to_owned(),
            code: Some("secret-code".to_owned()),
        };
        let shown = format!("{request:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn the_kinds_are_written_as_snake_case_words() {
        assert_eq!(serde_json::to_string(&SignInProviderKind::Browser).unwrap(), "\"browser\"");
        assert_eq!(serde_json::to_string(&SignInProviderKind::Directory).unwrap(), "\"directory\"");
    }

    #[test]
    fn a_request_reads_back() {
        let json = r#"{"tenant":"acme","user_name":"ACME\\ana","password":"p"}"#;
        let request: DirectorySignInRequest = serde_json::from_str(json).unwrap();
        assert_eq!((request.tenant.as_str(), request.user_name.as_str()), ("acme", "ACME\\ana"));
        // An older client sends no code.
        assert_eq!(request.code, None);
        assert_eq!(serde_json::to_string(&request).unwrap(), json);
        let json =
            r#"{"tenant":"acme","user_name":"ana","password":"p","code":"ABCD-EFGH-2345-6789"}"#;
        let request: DirectorySignInRequest = serde_json::from_str(json).unwrap();
        assert_eq!(request.code.as_deref(), Some("ABCD-EFGH-2345-6789"));
    }
}
