// SPDX-License-Identifier: AGPL-3.0-only
//! What the provider methods take and give. Those that hold a state, a nonce, a verifier, a code
//! or something about a person show none of it in `Debug`.

use std::fmt;
use std::net::IpAddr;

use crate::clock::Timestamp;
use crate::directory::DirectorySettings;
use crate::ids::TenantId;

/// The claim of the provider's ID token that names an account for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectClaim {
    /// `sub`, which every OpenID Connect provider gives.
    Sub,
    /// `oid`, Microsoft Entra ID's id of a user in their organisation: its `sub` differs from one
    /// registered application to the next.
    Oid,
}

impl SubjectClaim {
    /// The claim's name in the token, and the `subject_claim` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sub => "sub",
            Self::Oid => "oid",
        }
    }

    /// The claim the `subject_claim` column names; the table holds no other word.
    pub(super) fn from_column(word: &str) -> Self {
        if word == Self::Oid.as_str() { Self::Oid } else { Self::Sub }
    }
}

/// A tenant's provider: an OpenID Connect provider or an LDAP directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInProviderSettings {
    /// What ties account links to the provider: an OpenID Connect provider's issuer URL, exactly as
    /// its ID tokens carry it, or `ldap:` and a directory's base DN in lower case.
    pub issuer: String,
    /// The name the server looks the secret up by (the client secret, or the directory's service
    /// account password); never the secret.
    pub secret_name: String,
    /// What people call the provider.
    pub label: String,
    /// Whether everybody may sign in with a password, or only the local administrators.
    pub password_sign_in: bool,
    /// Which kind of provider it is, with the settings only that kind has.
    pub kind: ProviderKind,
}

impl SignInProviderSettings {
    /// Whether the two would ask the same directory or provider in the same way: the same issuer,
    /// secret and kind with its settings. The label and the password rule play no part.
    pub(crate) fn asks_as(&self, other: &Self) -> bool {
        self.issuer == other.issuer
            && self.secret_name == other.secret_name
            && self.kind == other.kind
    }

    /// The directory's settings, when the provider is a directory.
    #[must_use]
    pub const fn directory(&self) -> Option<&DirectorySettings> {
        match &self.kind {
            ProviderKind::Directory(directory) => Some(directory),
            ProviderKind::OpenIdConnect { .. } => None,
        }
    }
}

/// Which kind of provider a tenant has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderKind {
    /// An OpenID Connect provider: the person signs in at it in their browser.
    OpenIdConnect {
        /// ERPCraft's registration at the provider.
        client_id: String,
        /// The claim that names an account.
        subject_claim: SubjectClaim,
    },
    /// An LDAP directory: the person types their directory name and password into ERPCraft.
    Directory(DirectorySettings),
}

impl ProviderKind {
    /// The `sign_in_providers.kind` column's value.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::OpenIdConnect { .. } => "oidc",
            Self::Directory(_) => "ldap",
        }
    }

    /// The claim that names an account, for an OpenID Connect provider.
    #[must_use]
    pub const fn subject_claim(&self) -> Option<SubjectClaim> {
        match self {
            Self::OpenIdConnect { subject_claim, .. } => Some(*subject_claim),
            Self::Directory(_) => None,
        }
    }

    /// Whether an account's id at `self` is its id at `other` too, given the same issuer: the same
    /// claim, or a directory of the same kind, since each kind has an id attribute of its own.
    pub(crate) fn names_accounts_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Directory(one), Self::Directory(two)) => one.kind == two.kind,
            _ => self.subject_claim() == other.subject_claim(),
        }
    }
}

/// What a sign-in through the provider starts from: the client's side of it, and the provider's
/// issuer as the server read it.
#[derive(Clone, Copy)]
pub struct BeginProviderSignIn<'input> {
    /// The tenant's issuer.
    pub issuer: &'input str,
    /// The challenge of the client's verifier.
    pub client_challenge: &'input str,
    /// The client's state.
    pub client_state: &'input str,
    /// The port of 127.0.0.1 the client listens on.
    pub return_port: u16,
}

/// A sign-in that has begun: what the server sends to the provider.
#[derive(Clone, PartialEq, Eq)]
pub struct StartedProviderSignIn {
    /// The `state` parameter: the tenant's id, a dot and a token, of which only the hash is kept.
    pub state: String,
    /// The `nonce` the ID token must carry.
    pub nonce: String,
    /// The server's own code verifier, whose challenge goes to the provider.
    pub code_verifier: String,
    /// When the sign-in is given up.
    pub expires_at: Timestamp,
}

/// A sign-in that came back from the provider, taken once.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingProviderSignIn {
    /// The tenant it began in.
    pub tenant: TenantId,
    /// The issuer it was sent to.
    pub issuer: String,
    /// The `nonce` the ID token must carry.
    pub nonce: String,
    /// The server's code verifier.
    pub code_verifier: String,
    /// The challenge of the client's verifier.
    pub client_challenge: String,
    /// The client's state, to send back to it.
    pub client_state: String,
    /// The port of 127.0.0.1 the client listens on.
    pub return_port: u16,
}

/// Who the provider says signed in, once the server has verified the ID token.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderIdentity {
    /// The token's issuer.
    pub issuer: String,
    /// The value of the tenant's [`SubjectClaim`].
    pub subject: String,
    /// The account's email, only if the provider says it has verified it.
    pub verified_email: Option<String>,
}

/// What a client sends to turn its one-time code into a session.
#[derive(Clone, Copy)]
pub struct FinishProvider<'input> {
    /// The one-time code.
    pub code: &'input str,
    /// The verifier whose challenge began the sign-in.
    pub code_verifier: &'input str,
    /// The address the request came from, for the session's row.
    pub client_address: IpAddr,
}

impl fmt::Debug for BeginProviderSignIn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BeginProviderSignIn").field("issuer", &self.issuer).finish_non_exhaustive()
    }
}

impl fmt::Debug for StartedProviderSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartedProviderSignIn")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PendingProviderSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingProviderSignIn")
            .field("tenant", &self.tenant)
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ProviderIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderIdentity").field("issuer", &self.issuer).finish_non_exhaustive()
    }
}

impl fmt::Debug for FinishProvider<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FinishProvider").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn a_subject_claim_reads_back_from_its_column() {
        for claim in [SubjectClaim::Sub, SubjectClaim::Oid] {
            assert_eq!(SubjectClaim::from_column(claim.as_str()), claim);
        }
    }

    #[test]
    fn debug_shows_no_secret_and_nobody() {
        let secret = || "secret".to_owned();
        let began = BeginProviderSignIn {
            issuer: "https://id.example",
            client_challenge: "secret",
            client_state: "secret",
            return_port: 1,
        };
        let started = StartedProviderSignIn {
            state: secret(),
            nonce: secret(),
            code_verifier: secret(),
            expires_at: Timestamp::UNIX_EPOCH,
        };
        let pending = PendingProviderSignIn {
            tenant: TenantId(1),
            issuer: "https://id.example".to_owned(),
            nonce: secret(),
            code_verifier: secret(),
            client_challenge: secret(),
            client_state: secret(),
            return_port: 1,
        };
        let identity = ProviderIdentity {
            issuer: "https://id.example".to_owned(),
            subject: secret(),
            verified_email: Some("secret@example.com".to_owned()),
        };
        let finish = FinishProvider {
            code: "secret",
            code_verifier: "secret",
            client_address: Ipv4Addr::LOCALHOST.into(),
        };
        let shown = format!("{began:?} {started:?} {pending:?} {identity:?} {finish:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}
