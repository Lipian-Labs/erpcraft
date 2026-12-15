// SPDX-License-Identifier: AGPL-3.0-only
//! Which addresses are used at all: `https`, or plain `http` to this machine, where nothing
//! leaves it (the tests' provider, a server being tried out).

use thiserror::Error;
use url::{Host, Url};

/// The path of a provider's document under its issuer (OpenID Connect Discovery 1.0, section 4).
const DOCUMENT_PATH: &str = "/.well-known/openid-configuration";

/// An address that is not an origin this crate's rule allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("not an https origin (https://host[:port]), or an http one on this machine")]
pub struct InvalidOrigin;

/// `text` as an origin (`https://erp.example.com`, with a port if it is not the usual one and no
/// `/` at the end), by the rule the provider's own addresses follow: `https`, or `http` to this
/// machine; no user name, path, query or fragment.
///
/// # Errors
/// [`InvalidOrigin`].
pub fn web_origin(text: &str) -> Result<String, InvalidOrigin> {
    let url = secure_url(text).ok_or(InvalidOrigin)?;
    if url.path() != "/" || url.query().is_some() {
        return Err(InvalidOrigin);
    }
    Ok(url.origin().ascii_serialization())
}

/// `text` as a URL with a host, no user name, password or fragment, over `https` or to this
/// machine.
pub(crate) fn secure_url(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let plain = url.username().is_empty() && url.password().is_none() && url.fragment().is_none();
    let secure = match url.scheme() {
        "https" => url.host().is_some(),
        "http" => is_this_machine(&url),
        _ => false,
    };
    (plain && secure).then_some(url)
}

/// An address the document of `issuer` gives. An issuer elsewhere may not point this server at
/// plain `http` on the server's own machine.
pub(crate) fn endpoint_url(text: &str, issuer: &Url) -> Option<Url> {
    secure_url(text).filter(|url| url.scheme() == "https" || is_this_machine(issuer))
}

/// `issuer` as a URL, and where its document is.
pub(crate) fn document_url(issuer: &str) -> Option<(Url, Url)> {
    let parsed = secure_url(issuer).filter(|url| url.query().is_none())?;
    let document = Url::parse(&format!("{}{DOCUMENT_PATH}", issuer.trim_end_matches('/'))).ok()?;
    Some((parsed, document))
}

/// Whether `url`'s host is this machine.
pub(crate) fn is_this_machine(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_https_or_this_machine_and_nothing_more() {
        for (text, origin) in [
            ("https://erp.example.com", "https://erp.example.com"),
            ("https://erp.example.com/", "https://erp.example.com"),
            ("https://erp.example.com:8443", "https://erp.example.com:8443"),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
            ("http://localhost:8080/", "http://localhost:8080"),
            ("http://[::1]:8080", "http://[::1]:8080"),
        ] {
            assert_eq!(web_origin(text).as_deref(), Ok(origin), "{text}");
        }
        for text in [
            "",
            "erp.example.com",
            "http://erp.example.com",
            "http://127.0.0.1.example.com",
            "ftp://erp.example.com",
            "https://erp.example.com/erp",
            "https://erp.example.com/?a=b",
            "https://erp.example.com/#x",
            "https://ana:pw@erp.example.com",
        ] {
            assert_eq!(web_origin(text), Err(InvalidOrigin), "{text}");
        }
    }

    #[test]
    fn the_document_is_under_the_issuer_with_or_without_a_slash() {
        for issuer in ["https://id.example.com/t/v2.0", "https://id.example.com/t/v2.0/"] {
            let (_, document) = document_url(issuer).unwrap();
            let expected = "https://id.example.com/t/v2.0/.well-known/openid-configuration";
            assert_eq!(document.as_str(), expected);
        }
        assert!(document_url("https://id.example.com/?tenant=1").is_none());
        assert!(document_url("http://id.example.com").is_none());
    }

    #[test]
    fn only_a_provider_on_this_machine_may_name_plain_http_addresses() {
        let far = Url::parse("https://id.example.com").unwrap();
        let near = Url::parse("http://127.0.0.1:9000").unwrap();
        assert!(endpoint_url("http://127.0.0.1:9000/token", &near).is_some());
        assert!(endpoint_url("http://127.0.0.1:9000/token", &far).is_none());
        assert!(endpoint_url("https://id.example.com/token", &far).is_some());
        assert!(endpoint_url("http://id.example.com/token", &near).is_none());
    }
}
