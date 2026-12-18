// SPDX-License-Identifier: AGPL-3.0-only
//! [`CorsConfig`]: the browser origins whose pages may call the API from another origin, and the
//! environment variable that lists them. None by default: the server then sends no CORS header
//! at all, and a page on another origin can neither send the API's headers nor read its answers.
//!
//! Each origin is written exactly as a browser sends it in `Origin`, because it is compared byte
//! for byte: `http` or `https`, `://`, the host in lower case (IPv6 in brackets), a port only when
//! it is not the scheme's default, and nothing after (`https://erp.example.com`,
//! `http://127.0.0.1:8000`). Anything else is refused at start rather than left never to match:
//! `*` (any origin), `null` (the origin of sandboxed pages, files and redirected requests), a
//! path, a query, credentials, upper case and a default port written out. The parser is a few
//! lines over `http`'s `Authority`, which reads the host and port.

use std::str::FromStr;

use axum::http::uri::Authority;
use thiserror::Error;

use super::env::SettingsError;

/// The allowed origins, comma-separated.
const CORS_ORIGINS: &str = "ERPCRAFT_CORS_ORIGINS";

/// The separator between the origins of a list.
const LIST_SEPARATOR: char = ',';

/// Between the scheme and the host.
const SCHEME_SEPARATOR: &str = "://";

/// The port a browser leaves out of a plain `http` origin.
const HTTP_DEFAULT_PORT: u16 = 80;

/// The port a browser leaves out of an `https` origin.
const HTTPS_DEFAULT_PORT: u16 = 443;

/// Characters that end an origin's host and port in a URL; an origin has none of them.
const NOT_IN_AN_ORIGIN: [char; 6] = ['/', '?', '#', '@', '*', '\\'];

/// Text that is not an origin as a browser writes one; it holds the text, which is never a
/// secret.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[error("{0:?} is not an origin as a browser sends it (http or https, ://, host[:port])")]
pub struct InvalidOrigin(pub String);

/// The origins whose pages may call the API from another origin. Empty by default: CORS off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorsConfig {
    origins: Vec<String>,
}

impl CorsConfig {
    /// The origins in `origins`, each checked.
    ///
    /// # Errors
    /// [`InvalidOrigin`] for the first entry that is not an origin as a browser writes one.
    pub fn new<'a>(origins: impl IntoIterator<Item = &'a str>) -> Result<Self, InvalidOrigin> {
        let origins = origins.into_iter().map(checked_origin).collect::<Result<Vec<_>, _>>()?;
        Ok(Self { origins })
    }

    /// The allowed origins, as written.
    pub fn origins(&self) -> &[String] {
        &self.origins
    }

    /// Whether any origin is allowed, so the server answers CORS at all.
    pub fn is_enabled(&self) -> bool {
        !self.origins.is_empty()
    }

    /// Sets the list from `ERPCRAFT_CORS_ORIGINS` (read through `lookup`, which gives a
    /// variable's value by name), when it is set: comma-separated origins,
    /// `https://erp.example.com, http://127.0.0.1:8000`. Unset or empty, the list stays as it is.
    ///
    /// # Errors
    /// [`SettingsError::InvalidOrigins`] naming the variable, with the entry that is not an
    /// origin as its cause.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        if let Some(text) = lookup(CORS_ORIGINS) {
            *self = text.parse().map_err(|source| SettingsError::InvalidOrigins {
                variable: CORS_ORIGINS,
                source,
            })?;
        }
        Ok(())
    }
}

impl FromStr for CorsConfig {
    type Err = InvalidOrigin;

    /// A comma-separated list of origins; empty entries are skipped, so an empty text is an empty
    /// list (CORS off).
    fn from_str(text: &str) -> Result<Self, InvalidOrigin> {
        Self::new(text.split(LIST_SEPARATOR).filter(|entry| !entry.trim().is_empty()))
    }
}

/// `text`, trimmed, if it is an origin exactly as a browser writes it in `Origin`.
fn checked_origin(text: &str) -> Result<String, InvalidOrigin> {
    let invalid = || InvalidOrigin(text.to_owned());
    let origin = text.trim();
    let (scheme, host_and_port) = origin.split_once(SCHEME_SEPARATOR).ok_or_else(invalid)?;
    let default_port = match scheme {
        "http" => HTTP_DEFAULT_PORT,
        "https" => HTTPS_DEFAULT_PORT,
        _ => return Err(invalid()),
    };
    if !is_plain_host_and_port(host_and_port) {
        return Err(invalid());
    }
    let authority = Authority::from_str(host_and_port).map_err(|_| invalid())?;
    // The port is read from the text, not from `Authority`: it takes digits past 65535 and then
    // answers that there is no port.
    let port = match port_text(host_and_port) {
        Some(digits) => Some(port_number(digits).ok_or_else(invalid)?),
        None => None,
    };
    if authority.host().is_empty() || port == Some(default_port) {
        return Err(invalid());
    }
    Ok(origin.to_owned())
}

/// What follows the host's last colon in `host_and_port`, if it has one: after the closing bracket
/// of an IPv6 address, or after the last colon of a name or an IPv4 address.
fn port_text(host_and_port: &str) -> Option<&str> {
    match host_and_port.rsplit_once(']') {
        Some((_, after)) => after.strip_prefix(':'),
        None => host_and_port.rsplit_once(':').map(|(_, port)| port),
    }
}

/// `digits` as a port: ASCII digits only (no sign, not empty), from 1 to 65535.
fn port_number(digits: &str) -> Option<u16> {
    let digits_only = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    digits.parse::<u16>().ok().filter(|port| digits_only && *port != 0)
}

/// Whether `text` could be a browser's host and port: visible ASCII in lower case, none of the
/// characters that end them in a URL, and no empty port.
fn is_plain_host_and_port(text: &str) -> bool {
    let visible = text.bytes().all(|byte| byte.is_ascii_graphic());
    let lower_case = !text.bytes().any(|byte| byte.is_ascii_uppercase());
    let plain = !text.contains(NOT_IN_AN_ORIGIN);
    !text.is_empty() && visible && lower_case && plain && !text.ends_with(':')
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn origins_as_a_browser_writes_them_are_taken() {
        for origin in [
            "https://erp.example.com",
            "http://127.0.0.1:8000",
            "http://localhost:3000",
            "http://[::1]:8080",
            "https://erp.example.com:8443",
            " https://padded.example ",
        ] {
            let config = CorsConfig::new([origin]).unwrap();
            assert_eq!(config.origins(), [origin.trim()], "{origin:?}");
        }
    }

    #[test]
    fn anything_a_browser_would_never_send_as_an_origin_is_refused() {
        for bad in [
            "*",
            "null",
            "erp.example.com",
            "ftp://erp.example.com",
            "HTTPS://erp.example.com",
            "https://ERP.example.com",
            "https://erp.example.com/",
            "https://erp.example.com/app",
            "https://erp.example.com?x=1",
            "https://erp.example.com#top",
            "https://user@erp.example.com",
            "https://*.example.com",
            "https://erp.example.com:",
            "https://erp.example.com:443",
            "http://erp.example.com:80",
            "http://erp.example.com:99999",
            "http://erp.example.com:0",
            "http://erp.example.com:+8080",
            "https://",
            "https://exa mple.com",
            "https://société.example",
        ] {
            assert_eq!(CorsConfig::new([bad]), Err(InvalidOrigin(bad.to_owned())), "{bad:?}");
        }
    }

    #[test]
    fn a_list_is_comma_separated_and_an_empty_one_is_off() {
        let list: CorsConfig = " https://a.example , http://127.0.0.1:8000,".parse().unwrap();
        assert_eq!(list.origins(), ["https://a.example", "http://127.0.0.1:8000"]);
        assert!(list.is_enabled());
        assert!(!"".parse::<CorsConfig>().unwrap().is_enabled());
        assert!(!" , ".parse::<CorsConfig>().unwrap().is_enabled());
        assert!(!CorsConfig::default().is_enabled());
        assert!("https://a.example, *".parse::<CorsConfig>().is_err());
    }

    #[test]
    fn the_variable_sets_the_list_and_is_checked() {
        let read = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> =
                pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
            let mut cors = CorsConfig::default();
            cors.read_env(|name: &str| map.get(name).cloned()).map(|()| cors)
        };
        assert!(!read(&[]).unwrap().is_enabled());
        let set = read(&[(CORS_ORIGINS, "https://erp.example.com")]).unwrap();
        assert_eq!(set.origins(), ["https://erp.example.com"]);
        let bad = read(&[(CORS_ORIGINS, "https://erp.example.com/")]).unwrap_err();
        let expected = SettingsError::InvalidOrigins {
            variable: "ERPCRAFT_CORS_ORIGINS",
            source: InvalidOrigin("https://erp.example.com/".to_owned()),
        };
        assert_eq!(bad, expected);
        // The message names the variable only; the entry is in the cause.
        assert_eq!(bad.to_string(), "ERPCRAFT_CORS_ORIGINS is not valid");
    }
}
