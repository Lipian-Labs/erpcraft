// SPDX-License-Identifier: AGPL-3.0-only
//! A directory to set, as typed, and the checks on it. The table's own checks are the last line.
//!
//! The issuer is not made here: it is `ldap:` and the base DN through Postgres's `lower()`, which
//! the table checks it against, so Rust's idea of lower case can never disagree with it.

use std::net::Ipv6Addr;

use super::types::{DirectoryKind, DirectorySecurity, DirectorySettings};
use crate::provider::{
    ProviderFieldError, ProviderKind, SignInProviderSettings, is_label, is_secret_name,
};

/// The most servers a directory has.
const MAX_SERVERS: usize = 5;
/// The longest DN `sign_in_directories` holds.
const MAX_DN_CHARS: usize = 250;
/// The longest host name: DNS's limit.
const MAX_HOST_CHARS: usize = 253;
/// The longest text in brackets an IPv6 address can be.
const MAX_IPV6_CHARS: usize = 45;
/// The longest port, in digits.
const MAX_PORT_DIGITS: usize = 5;

/// A directory to set, as typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewSignInDirectory<'input> {
    /// Which directory it is.
    pub kind: DirectoryKind,
    /// LDAPS or StartTLS.
    pub security: DirectorySecurity,
    /// 1 to 5 of `host` or `host:port`, tried in order.
    pub servers: &'input [String],
    /// Where entries are looked for.
    pub base_dn: &'input str,
    /// The read-only service account that looks people up.
    pub bind_dn: &'input str,
    /// The name the server looks the service account's password up by; never the password.
    pub secret_name: &'input str,
    /// The name of a file of certificates to trust for this directory alone; `None` for the
    /// system's.
    pub ca_name: Option<&'input str>,
    /// What people call the directory, trimmed. When nobody says: what the tenant calls the same
    /// directory already, or else the kind's name.
    pub label: Option<&'input str>,
}

impl NewSignInDirectory<'_> {
    /// The settings to store, with `issuer` (made by Postgres from the base DN) for a tenant
    /// whose provider now is `old`: with its password rule, or passwords for everybody when it has
    /// none.
    ///
    /// # Errors
    /// The first setting refused.
    pub(super) fn check(
        &self,
        old: Option<&SignInProviderSettings>,
        issuer: String,
    ) -> Result<SignInProviderSettings, ProviderFieldError> {
        let servers = self.check_servers()?;
        if !is_dn(self.base_dn) {
            return Err(ProviderFieldError::BaseDn);
        }
        if !is_dn(self.bind_dn) {
            return Err(ProviderFieldError::BindDn);
        }
        if !is_secret_name(self.secret_name) {
            return Err(ProviderFieldError::SecretName);
        }
        if self.ca_name.is_some_and(|name| !is_secret_name(name)) {
            return Err(ProviderFieldError::CaName);
        }
        let label = self.label_for(old, &issuer);
        if !is_label(&label) {
            return Err(ProviderFieldError::Label);
        }
        let directory = DirectorySettings {
            kind: self.kind,
            security: self.security,
            servers,
            base_dn: self.base_dn.to_owned(),
            bind_dn: self.bind_dn.to_owned(),
            ca_name: self.ca_name.map(str::to_owned),
        };
        Ok(SignInProviderSettings {
            issuer,
            secret_name: self.secret_name.to_owned(),
            label,
            password_sign_in: old.is_none_or(|old| old.password_sign_in),
            kind: ProviderKind::Directory(directory),
        })
    }

    /// The servers as typed, if there are 1 to 5 and each is one.
    fn check_servers(&self) -> Result<Vec<String>, ProviderFieldError> {
        let is_taken = (1..=MAX_SERVERS).contains(&self.servers.len())
            && self.servers.iter().all(|server| is_server(server));
        if is_taken { Ok(self.servers.to_vec()) } else { Err(ProviderFieldError::Servers) }
    }

    /// The label typed, trimmed; with none, the one the tenant gives the same directory already,
    /// or the kind's name.
    fn label_for(&self, old: Option<&SignInProviderSettings>, issuer: &str) -> String {
        match (self.label, old.filter(|old| old.issuer == issuer)) {
            (Some(typed), _) => typed.trim().to_owned(),
            (None, Some(old)) => old.label.clone(),
            (None, None) => self.kind.display_name().to_owned(),
        }
    }
}

/// Whether `text` is a DN the table holds: 1 to 250 characters with no space at either end, at
/// least one `=` and no control character. The directory decides whether it names anything.
fn is_dn(text: &str) -> bool {
    (1..=MAX_DN_CHARS).contains(&text.chars().count())
        && text.trim() == text
        && text.contains('=')
        && !text.chars().any(char::is_control)
}

/// Whether `text` is `host` or `host:port`: a DNS name or IPv4 address, or an IPv6 address in
/// brackets, and a port from 1 to 65535.
fn is_server(text: &str) -> bool {
    let (host, port) = split_port(text);
    port.is_none_or(is_port) && is_host(host)
}

/// The host and the port of `text`, if it names one.
fn split_port(text: &str) -> (&str, Option<&str>) {
    if text.starts_with('[') {
        let after_bracket = text.find(']').and_then(|end| end.checked_add(1));
        let Some((host, rest)) = after_bracket.and_then(|at| text.split_at_checked(at)) else {
            return (text, None);
        };
        return match rest.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if rest.is_empty() => (host, None),
            // Something after the brackets that is no port: the whole is no host either.
            None => (text, None),
        };
    }
    match text.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (text, None),
    }
}

fn is_port(text: &str) -> bool {
    let is_digits = (1..=MAX_PORT_DIGITS).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_digit());
    is_digits && text.parse::<u16>().is_ok_and(|port| port > 0)
}

fn is_host(text: &str) -> bool {
    if let Some(inner) = text.strip_prefix('[') {
        let address = inner.strip_suffix(']').unwrap_or("");
        return address.len() <= MAX_IPV6_CHARS && address.parse::<Ipv6Addr>().is_ok();
    }
    let ends_alphanumeric =
        |byte: Option<u8>| byte.is_some_and(|byte| byte.is_ascii_alphanumeric());
    (1..=MAX_HOST_CHARS).contains(&text.len())
        && ends_alphanumeric(text.bytes().next())
        && ends_alphanumeric(text.bytes().last())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "ldap:dc=contoso,dc=com";

    fn servers() -> Vec<String> {
        vec!["dc1.contoso.com".to_owned(), "dc2.contoso.com:3269".to_owned()]
    }

    fn new(servers: &[String]) -> NewSignInDirectory<'_> {
        NewSignInDirectory {
            kind: DirectoryKind::ActiveDirectory,
            security: DirectorySecurity::Ldaps,
            servers,
            base_dn: "DC=contoso,DC=com",
            bind_dn: "CN=erpcraft,OU=Service,DC=contoso,DC=com",
            secret_name: "contoso-ldap",
            ca_name: Some("contoso-ca"),
            label: None,
        }
    }

    #[test]
    fn a_directory_keeps_what_was_typed_and_is_named_after_its_kind() {
        let servers = servers();
        let settings = new(&servers).check(None, ISSUER.to_owned()).unwrap();
        assert_eq!(settings.label, "Active Directory");
        assert!(settings.password_sign_in);
        let ProviderKind::Directory(directory) = settings.kind else { panic!("not a directory") };
        assert_eq!(directory.servers, servers);
        assert_eq!(directory.base_dn, "DC=contoso,DC=com");
        assert_eq!(directory.ca_name.as_deref(), Some("contoso-ca"));
    }

    #[test]
    fn a_label_left_out_stays_for_the_same_directory() {
        let servers = servers();
        let typed = NewSignInDirectory { label: Some(" Contoso "), ..new(&servers) };
        let mut old = typed.check(None, ISSUER.to_owned()).unwrap();
        old.password_sign_in = false;
        let same = new(&servers).check(Some(&old), ISSUER.to_owned()).unwrap();
        assert_eq!((same.label.as_str(), same.password_sign_in), ("Contoso", false));
        let moved = new(&servers).check(Some(&old), "ldap:dc=acme,dc=com".to_owned()).unwrap();
        assert_eq!(moved.label, "Active Directory");
    }

    #[test]
    fn each_server_out_of_shape_is_refused() {
        for server in [
            "",
            " dc1.contoso.com",
            "dc1.contoso.com ",
            "-dc1.contoso.com",
            "dc1.contoso.com.",
            "ldaps://dc1.contoso.com",
            "dc1.contoso.com:0",
            "dc1.contoso.com:65536",
            "dc1.contoso.com:+636",
            "dc1.contoso.com:",
            "dc1_contoso.com",
            "::1",
            "[::1",
            "[not-an-address]:636",
            "[::1]x",
            &"a".repeat(254),
        ] {
            let typed = [server.to_owned()];
            let refused = new(&typed).check(None, ISSUER.to_owned());
            assert_eq!(refused, Err(ProviderFieldError::Servers), "{server:?}");
        }
        let six: Vec<String> = (1..=6).map(|n| format!("dc{n}.contoso.com")).collect();
        assert_eq!(new(&six).check(None, ISSUER.to_owned()), Err(ProviderFieldError::Servers));
        assert_eq!(new(&[]).check(None, ISSUER.to_owned()), Err(ProviderFieldError::Servers));
    }

    #[test]
    fn hosts_ipv4_and_ipv6_with_or_without_a_port_are_taken() {
        for server in ["dc1", "10.0.0.5", "10.0.0.5:636", "[::1]", "[fd00::5]:3269", "a-b.c-d.e"] {
            assert!(is_server(server), "{server}");
        }
    }

    #[test]
    fn each_other_setting_out_of_shape_is_named() {
        let servers = servers();
        let check = |typed: NewSignInDirectory<'_>| typed.check(None, ISSUER.to_owned());
        let long = format!("dc={}", "a".repeat(248));
        for dn in ["", " DC=contoso", "DC=contoso ", "contoso", "DC=con\ntoso", &long] {
            let refused = check(NewSignInDirectory { base_dn: dn, ..new(&servers) });
            assert_eq!(refused, Err(ProviderFieldError::BaseDn), "{dn:?}");
            let refused = check(NewSignInDirectory { bind_dn: dn, ..new(&servers) });
            assert_eq!(refused, Err(ProviderFieldError::BindDn), "{dn:?}");
        }
        let refused = check(NewSignInDirectory { secret_name: "The Secret", ..new(&servers) });
        assert_eq!(refused, Err(ProviderFieldError::SecretName));
        let refused = check(NewSignInDirectory { ca_name: Some("../ca"), ..new(&servers) });
        assert_eq!(refused, Err(ProviderFieldError::CaName));
        let refused = check(NewSignInDirectory { label: Some(" "), ..new(&servers) });
        assert_eq!(refused, Err(ProviderFieldError::Label));
        let longest = format!("dc={}", "a".repeat(247));
        assert!(check(NewSignInDirectory { base_dn: &longest, ..new(&servers) }).is_ok());
    }
}
