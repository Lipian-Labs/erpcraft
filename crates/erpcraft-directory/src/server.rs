// SPDX-License-Identifier: AGPL-3.0-only
//! A server as configured (`host` or `host:port`) turned into the address ldap3 connects to.
//! Pure: nothing here touches the network.

use crate::kind::Security;

/// The longest host name DNS allows.
const MAX_HOST_LEN: usize = 253;

/// One server to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// The server as configured, for the log.
    pub(crate) server: String,
    /// The LDAP URL: `ldaps://host:port` or `ldap://host:port`. ldap3 checks the certificate
    /// against the host part.
    pub(crate) url: String,
}

/// The URL to connect to `server` with `security`, or `None` if it is not `host` or
/// `host:port`. The host is a DNS name or an IPv4 address; IPv6 literals are not taken, since a
/// certificate is checked against the name the URL gives and directories are named by DNS.
pub(crate) fn target(server: &str, security: Security) -> Option<Target> {
    let (host, port) = match server.split_once(':') {
        Some((host, port)) => (host, parse_port(port)?),
        None => (server, security.default_port()),
    };
    if !is_host(host) {
        return None;
    }
    // StartTLS begins on a plain `ldap` connection; ldap3 sends StartTLS before anything else.
    let scheme = match security {
        Security::Ldaps => "ldaps",
        Security::StartTls => "ldap",
    };
    let url = format!("{scheme}://{}:{port}", host.to_ascii_lowercase());
    Some(Target { server: server.to_owned(), url })
}

/// A port: 1 to 65535, in digits only.
fn parse_port(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|port| *port != 0)
}

/// A DNS name or an IPv4 address: labels of letters, digits and hyphens, not starting or ending
/// with a hyphen, separated by dots.
fn is_host(host: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    !host.is_empty() && host.len() <= MAX_HOST_LEN && host.split('.').all(is_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(server: &str, security: Security) -> Option<String> {
        target(server, security).map(|target| target.url)
    }

    #[test]
    fn a_server_takes_the_port_of_its_security_unless_it_names_one() {
        for (server, security, expected) in [
            ("dc1.contoso.com", Security::Ldaps, "ldaps://dc1.contoso.com:636"),
            ("dc1.contoso.com", Security::StartTls, "ldap://dc1.contoso.com:389"),
            ("DC1.Contoso.com:3269", Security::Ldaps, "ldaps://dc1.contoso.com:3269"),
            ("localhost:10636", Security::StartTls, "ldap://localhost:10636"),
            ("10.0.0.5", Security::Ldaps, "ldaps://10.0.0.5:636"),
        ] {
            assert_eq!(url(server, security).as_deref(), Some(expected), "{server}");
        }
    }

    #[test]
    fn nothing_but_a_host_and_a_port_is_taken() {
        for server in [
            "",
            ":636",
            "dc1:",
            "dc1:0",
            "dc1:65536",
            "dc1:+636",
            "dc1:636:1",
            "ldaps://dc1",
            "dc1/o=x",
            "dc1?x",
            "user@dc1",
            "dc1 .contoso.com",
            "-dc1.contoso.com",
            "dc1..contoso.com",
            "[::1]:636",
            "::1",
            "dc1%2f",
            "dc1#",
            "dç1",
        ] {
            assert_eq!(url(server, Security::Ldaps), None, "{server:?}");
        }
    }
}
