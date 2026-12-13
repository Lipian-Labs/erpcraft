// SPDX-License-Identifier: AGPL-3.0-only
//! Which server the program talks to: the first argument, else `ERPCRAFT_SERVER_URL`. Both are
//! read as the operating system gives them (`args_os`, `var_os`), so an argument that is not
//! valid Unicode is refused with a message instead of panicking. Only the scheme is checked
//! here; `erpcraft_client::Client::new` checks the rest (plain `http` only to this machine, no
//! query or fragment).

use std::ffi::OsString;
use std::fmt;

/// The environment variable that names the server when no argument does.
pub(crate) const SERVER_URL_VARIABLE: &str = "ERPCRAFT_SERVER_URL";

/// Where a server URL was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// The program's first argument.
    Argument,
    /// The environment variable [`SERVER_URL_VARIABLE`].
    Variable,
}

impl fmt::Display for Source {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Argument => formatter.write_str("the first argument"),
            Self::Variable => formatter.write_str(SERVER_URL_VARIABLE),
        }
    }
}

/// Why no server URL could be taken.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AddressError {
    /// Neither the argument nor the variable gives one.
    #[error(
        "no server URL: give it as the first argument or in ERPCRAFT_SERVER_URL, for example `erpcraft-desktop http://localhost:8080`"
    )]
    Missing,
    /// The argument or the variable is not valid Unicode, so it cannot be a URL.
    #[error(
        "{0} is not valid text; give the server URL in plain characters, such as `https://erp.example`"
    )]
    NotUnicode(Source),
    /// The one given is not an `http` or `https` URL.
    #[error("{0:?} is not an http or https URL; give one such as `https://erp.example`")]
    NotHttp(String),
}

/// The server's URL from this process's first argument, else from [`SERVER_URL_VARIABLE`].
pub(crate) fn server_url_from_environment() -> Result<String, AddressError> {
    server_url(std::env::args_os().nth(1), std::env::var_os(SERVER_URL_VARIABLE))
}

/// The server's URL from the first argument, else from the variable; an empty one counts as
/// none. An argument that is not valid Unicode is refused, not passed over for the variable.
pub(crate) fn server_url(
    argument: Option<OsString>,
    variable: Option<OsString>,
) -> Result<String, AddressError> {
    let url = match given(argument, Source::Argument)? {
        Some(url) => url,
        None => given(variable, Source::Variable)?.ok_or(AddressError::Missing)?,
    };
    let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("http" | "https") => Ok(url),
        _ => Err(AddressError::NotHttp(url)),
    }
}

/// `value` as trimmed text, `None` when absent or empty.
fn given(value: Option<OsString>, source: Source) -> Result<Option<String>, AddressError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let text = value.into_string().map_err(|_| AddressError::NotUnicode(source))?;
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<OsString> {
        Some(OsString::from(text))
    }

    /// Something the operating system can pass that is not valid Unicode: a lone byte `0xFF`
    /// on Unix, an unpaired surrogate on Windows.
    #[cfg(unix)]
    fn not_unicode() -> OsString {
        use std::os::unix::ffi::OsStringExt as _;
        OsString::from_vec(vec![b'h', 0xFF])
    }

    #[cfg(windows)]
    fn not_unicode() -> OsString {
        use std::os::windows::ffi::OsStringExt as _;
        const UNPAIRED_SURROGATE: u16 = 0xD800;
        OsString::from_wide(&[u16::from(b'h'), UNPAIRED_SURROGATE])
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

    #[test]
    fn text_that_is_not_unicode_is_refused_with_where_it_came_from() {
        assert_eq!(
            server_url(Some(not_unicode()), some("https://erp.example")),
            Err(AddressError::NotUnicode(Source::Argument))
        );
        assert_eq!(
            server_url(None, Some(not_unicode())),
            Err(AddressError::NotUnicode(Source::Variable))
        );
        assert_eq!(
            AddressError::NotUnicode(Source::Variable).to_string(),
            "ERPCRAFT_SERVER_URL is not valid text; give the server URL in plain characters, such as `https://erp.example`"
        );
    }
}
