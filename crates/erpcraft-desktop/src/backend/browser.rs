// SPDX-License-Identifier: AGPL-3.0-only
//! Opening the system browser for a sign-in through the provider, and which pages it may be
//! sent to: `https` anywhere, plain `http` only to this machine (`127.0.0.0/8`, `[::1]` or
//! `localhost`, a provider run locally for development), never with a user name or password in
//! the URL. The page comes from the server, so this is the last check before another program
//! is handed it: a `file:`, `javascript:` or other URL never reaches the operating system's
//! handler.

use std::io;

use url::{Host, Url};

/// Opens a page in the user's browser. The program's is [`SystemBrowser`]; the tests put one
/// in its place that never opens anything.
pub(crate) trait Browser: Send + Sync + 'static {
    /// Opens `url`, which [`openable`] has passed. May block for a moment (the operating
    /// system's launcher is started and watched briefly), so it is called off the runtime's
    /// threads.
    ///
    /// # Errors
    /// Why the browser could not be opened.
    fn open(&self, url: &str) -> io::Result<()>;
}

/// The operating system's default browser, through the `open` crate: `xdg-open` and its
/// fellows on Linux, the shell's association on Windows (the URL travels as an environment
/// variable, never through a command line a shell parses).
pub(crate) struct SystemBrowser;

impl Browser for SystemBrowser {
    fn open(&self, url: &str) -> io::Result<()> {
        open::that_detached(url)
    }
}

/// `text` as a page the browser may be sent to, or `None`: not a URL, a scheme other than
/// `https` and `http`, `http` to another machine, or a user name or password in it.
pub(crate) fn openable(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let anonymous = url.username().is_empty() && url.password().is_none();
    let allowed = match url.scheme() {
        "https" => url.host().is_some(),
        "http" => url.host().is_some_and(is_this_machine),
        _ => false,
    };
    (anonymous && allowed).then_some(url)
}

/// Whether `host` is this machine: a loopback address, or `localhost` (which the system
/// resolves to one, RFC 6761).
fn is_this_machine(host: Host<&str>) -> bool {
    match host {
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
        Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_anywhere_and_http_to_this_machine_may_be_opened() {
        for allowed in [
            "https://login.microsoftonline.com/tenant/oauth2/v2.0/authorize?client_id=x&state=y",
            "https://sso.acme.example:8443/auth",
            "http://127.0.0.1:8180/realms/acme/protocol/openid-connect/auth",
            "http://127.1.2.3/auth",
            "http://[::1]:9000/auth",
            "http://localhost:8180/auth",
        ] {
            assert!(openable(allowed).is_some(), "{allowed}");
        }
    }

    #[test]
    fn anything_else_is_never_opened() {
        for refused in [
            "http://login.example/authorize",
            "http://127.0.0.1.attacker.example/authorize",
            "http://10.0.0.1/authorize",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ftp://login.example/",
            "data:text/html,<p>hi</p>",
            "mailto:admin@example.com",
            "https://user:secret@login.example/authorize",
            "https://user@login.example/authorize",
            "login.example/authorize",
            "",
        ] {
            assert!(openable(refused).is_none(), "{refused}");
        }
    }
}
