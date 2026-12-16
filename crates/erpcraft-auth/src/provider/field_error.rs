// SPDX-License-Identifier: AGPL-3.0-only
//! Why a provider's settings are refused.

use thiserror::Error;

/// The setting refused, and what it must be. No message repeats what was typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ProviderFieldError {
    /// The issuer is no URL ERPCraft may trust.
    #[error(
        "the issuer must be the https URL the provider publishes, written exactly as it publishes \
         it, with no user name, query or fragment, and at most 255 characters (plain http only for \
         localhost, 127.0.0.1 or [::1])"
    )]
    Issuer,
    /// One of Microsoft Entra ID's issuers that take accounts of any organisation.
    #[error(
        "the issuers `common`, `organizations` and `consumers` accept accounts of any \
         organisation: use your own directory's, https://login.microsoftonline.com/<directory \
         id>/v2.0"
    )]
    SharedIssuer,
    /// The client id is empty, too long or not visible ASCII.
    #[error("the client id must be 1 to 255 visible ASCII characters, with no space")]
    ClientId,
    /// The secret's name has another shape.
    #[error("the secret's name must be 1 to 63 of a-z, 0-9, `-` and `_`; it is not the secret")]
    SecretName,
    /// The label is empty, too long or holds a control character.
    #[error("the label must be 1 to 60 characters, with no line break or other control character")]
    Label,
    /// A directory's servers are none, too many, or one is not `host` or `host:port`.
    #[error(
        "give 1 to 5 servers, each a host name or IPv4 address with an optional port from 1 to \
         65535 (`dc1.example.com`, `dc1.example.com:3269`), with no `ldap://` in front; IPv6 \
         addresses are not supported"
    )]
    Servers,
    /// A directory's base DN has another shape.
    #[error(
        "the base DN must be 1 to 250 characters with at least one `=` (`DC=example,DC=com`), no \
         space at either end and no line break or other control character"
    )]
    BaseDn,
    /// The DN of a directory's service account has another shape.
    #[error(
        "the service account's DN must be 1 to 250 characters with at least one `=`, no space at \
         either end and no line break or other control character"
    )]
    BindDn,
    /// The name of a directory's file of certificates has another shape.
    #[error("the CA file's name must be 1 to 63 of a-z, 0-9, `-` and `_`")]
    CaName,
}
