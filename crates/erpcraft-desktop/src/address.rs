// SPDX-License-Identifier: AGPL-3.0-only
//! Which server the program talks to: the first argument, else `ERPCRAFT_SERVER_URL`. Only the
//! scheme is checked here; `erpcraft_client::Client::new` checks the rest (plain `http` only to
//! this machine, no query or fragment).

/// The environment variable that names the server when no argument does.
pub(crate) const SERVER_URL_VARIABLE: &str = "ERPCRAFT_SERVER_URL";

/// Why no server URL could be taken.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AddressError {
    /// Neither the argument nor the variable gives one.
    #[error(
        "no server URL: give it as the first argument or in ERPCRAFT_SERVER_URL, for example `erpcraft-desktop http://localhost:8080`"
    )]
    Missing,
    /// The one given is not an `http` or `https` URL.
    #[error("{0:?} is not an http or https URL; give one such as `https://erp.example`")]
    NotHttp(String),
}

/// The server's URL from the first argument, else from the variable; an empty one counts as
/// none.
pub(crate) fn server_url(
    argument: Option<String>,
    variable: Option<String>,
) -> Result<String, AddressError> {
    let given = |value: Option<String>| {
        value.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty())
    };
    let url = given(argument).or_else(|| given(variable)).ok_or(AddressError::Missing)?;
    let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("http" | "https") => Ok(url),
        _ => Err(AddressError::NotHttp(url)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn the_argument_comes_before_the_variable() {
        let url = server_url(some("https://erp.example"), some("http://localhost:8080"));
        assert_eq!(url, Ok("https://erp.example".to_owned()));
    }

    #[test]
    fn the_variable_serves_when_no_argument_is_given() {
        assert_eq!(
            server_url(None, some("http://localhost:8080")),
            Ok("http://localhost:8080".to_owned())
        );
        assert_eq!(
            server_url(some("  "), some("HTTPS://erp.example")),
            Ok("HTTPS://erp.example".to_owned())
        );
    }

    #[test]
    fn neither_is_refused() {
        assert_eq!(server_url(None, None), Err(AddressError::Missing));
        assert_eq!(server_url(some(""), some(" ")), Err(AddressError::Missing));
    }

    #[test]
    fn a_url_that_is_not_http_is_refused() {
        let refused = |text: &str| Err(AddressError::NotHttp(text.to_owned()));
        assert_eq!(server_url(some("erp.example"), None), refused("erp.example"));
        assert_eq!(server_url(some("ftp://erp.example"), None), refused("ftp://erp.example"));
        assert_eq!(server_url(some("httpx://erp.example"), None), refused("httpx://erp.example"));
    }
}
