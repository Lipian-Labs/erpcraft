// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed's address: the client's base URL with its scheme switched (`https` to `wss`,
//! `http` to `ws`) and its path prefix kept, then [`CHANGES_PATH`]. The base URL was checked
//! when the client was built, so plain `ws` is used exactly when the client was allowed plain
//! `http` (this machine, or [`crate::Client::new_insecure_http`]).

use erpcraft_api::CHANGES_PATH;

use crate::error::ClientError;

/// The WebSocket URL of the change feed under `base` (a checked base URL without a trailing
/// `/`).
///
/// # Errors
/// [`ClientError::InvalidBaseUrl`] for a scheme other than `http` or `https`, which a checked
/// base URL never has.
pub(crate) fn feed_url(base: &str) -> Result<String, ClientError> {
    let invalid = || ClientError::InvalidBaseUrl(base.to_owned());
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let switched = if scheme.eq_ignore_ascii_case("https") {
        "wss"
    } else if scheme.eq_ignore_ascii_case("http") {
        "ws"
    } else {
        return Err(invalid());
    };
    Ok(format!("{switched}://{rest}{CHANGES_PATH}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_becomes_wss_and_the_prefix_is_kept() {
        assert_eq!(
            feed_url("https://erp.example/base").unwrap(),
            "wss://erp.example/base/api/v1/changes"
        );
        assert_eq!(feed_url("https://erp.example").unwrap(), "wss://erp.example/api/v1/changes");
    }

    #[test]
    fn plain_http_becomes_plain_ws() {
        assert_eq!(
            feed_url("http://127.0.0.1:8000").unwrap(),
            "ws://127.0.0.1:8000/api/v1/changes"
        );
        let loopback = feed_url("HTTP://[::1]:8080/erp").unwrap();
        assert_eq!(loopback, "ws://[::1]:8080/erp/api/v1/changes");
    }

    #[test]
    fn another_scheme_is_refused() {
        for base in ["ftp://erp.example", "erp.example"] {
            assert!(matches!(feed_url(base), Err(ClientError::InvalidBaseUrl(_))), "{base}");
        }
    }

    #[test]
    fn the_client_base_url_is_the_one_switched() {
        let client = crate::Client::new("https://erp.example/base/").unwrap();
        assert_eq!(
            feed_url(client.base_url()).unwrap(),
            "wss://erp.example/base/api/v1/changes"
        );
    }
}
