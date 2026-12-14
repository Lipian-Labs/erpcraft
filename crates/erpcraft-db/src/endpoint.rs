// SPDX-License-Identifier: AGPL-3.0-only
//! The TLS guard, shared by erpcraft-admin and erpcraft-server: a connection that leaves this
//! machine must have its `sslmode` named in the URL, because the URL carries the role's password
//! and sqlx's default mode, `prefer`, falls back to plaintext when TLS is declined. It judges the
//! endpoint sqlx will connect to, not the URL's text. In sqlx-postgres 0.9.1:
//!
//! - `PgConnectOptions::from_str` parses the URL with the `url` crate (`options/parse.rs`,
//!   `from_str`), starting from `new_without_pgpass` (`options/mod.rs`), which reads `PGHOST`,
//!   `PGPORT`, `PGHOSTADDR` (kept only if it parses as an IP address), `PGSSLMODE` and the other
//!   `PG*` variables.
//! - The URL's host replaces `PGHOST`; a host starting with `/` (percent-decoded) is a socket
//!   folder. Then `url.query_pairs()`, percent-decoded keys and values from the query only (never
//!   the fragment), in order: `sslmode`/`ssl-mode` set the mode, `host` sets the socket (a value
//!   starting with `/`) or the host, `hostaddr` sets the address (it must parse, or the URL is
//!   refused); a later pair wins.
//! - Connecting (`connection/stream.rs`, `PgStream::connect`) uses the socket when there is one
//!   (or the host starts with `/`), else TCP to the `hostaddr` if set, else to the host.
//!
//! The options expose the host and the socket but not the address, so the address is worked out
//! as sqlx does: the URL's last `hostaddr`, else `PGHOSTADDR` if it parses (its value is passed
//! in, so tests set no environment). `PGSSLMODE` alone is not enough: the mode must be in the URL,
//! where the operator sees it.

use std::fmt;
use std::net::IpAddr;

use sqlx::postgres::PgConnectOptions;
use thiserror::Error;
use url::Url;

/// The variable sqlx takes a server address from when the URL gives none.
pub const HOST_ADDRESS_VAR: &str = "PGHOSTADDR";

/// The query keys sqlx reads as the TLS mode.
const SSL_MODE_KEYS: [&str; 2] = ["sslmode", "ssl-mode"];

/// The query key sqlx reads as the server's address.
const HOST_ADDRESS_KEY: &str = "hostaddr";

/// What makes the connection leave this machine. Its text names the source, never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteEndpoint {
    /// The host (from the URL, its `host` parameter, or `PGHOST`).
    Host,
    /// The URL's `hostaddr` parameter.
    HostAddress,
    /// `PGHOSTADDR`, inherited from the environment.
    EnvironmentHostAddress,
}

impl fmt::Display for RemoteEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Host => "a host on another machine",
            Self::HostAddress => "an address on another machine in its hostaddr parameter",
            Self::EnvironmentHostAddress => {
                "an address on another machine through PGHOSTADDR, which this environment sets \
                 (unset it, or name sslmode)"
            }
        })
    }
}

/// Why [`check_tls`] refused a URL. No message repeats the URL, a host or an address: the URL
/// carries the password. Each program names the variable that held the URL in its own error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TlsCheckError {
    /// The URL does not parse. Its parse error is not kept: it could repeat the URL, password and
    /// all. sqlx parses a URL the same way, so a URL sqlx took never gives this.
    #[error("the database URL is not a valid Postgres URL")]
    InvalidUrl,
    /// The connection would leave this machine without the URL naming its TLS mode.
    #[error(
        "the database URL reaches {0} without naming sslmode: add sslmode=verify-full to the URL \
         (or name a weaker mode on purpose), so the password never travels in clear"
    )]
    WithoutTls(RemoteEndpoint),
}

/// What the URL's query says, read as sqlx reads it.
#[derive(Debug, Default)]
struct Query {
    names_ssl_mode: bool,
    host_address: Option<IpAddr>,
}

/// Checks the TLS rule for `url`, already parsed by sqlx into `options`; `environment_address`
/// is the value of [`HOST_ADDRESS_VAR`], if set.
///
/// # Errors
/// [`TlsCheckError::WithoutTls`] naming what leaves this machine, or
/// [`TlsCheckError::InvalidUrl`] if the URL does not parse (sqlx parsed it the same way, so this
/// does not happen).
pub fn check_tls(
    url: &str,
    options: &PgConnectOptions,
    environment_address: Option<&str>,
) -> Result<(), TlsCheckError> {
    let parsed = Url::parse(url).map_err(|_| TlsCheckError::InvalidUrl)?;
    let query = read_query(&parsed);
    if query.names_ssl_mode {
        return Ok(());
    }
    match remote_endpoint(options, query.host_address, environment_address) {
        Some(endpoint) => Err(TlsCheckError::WithoutTls(endpoint)),
        None => Ok(()),
    }
}

/// The query's mode and last address, decoded as `url` decodes them for sqlx.
fn read_query(url: &Url) -> Query {
    let mut query = Query::default();
    for (key, value) in url.query_pairs() {
        if SSL_MODE_KEYS.contains(&&*key) {
            query.names_ssl_mode = true;
        } else if key == HOST_ADDRESS_KEY {
            query.host_address = value.parse().ok();
        }
    }
    query
}

/// What takes the connection off this machine, following sqlx's choice of socket, address and
/// host; `None` when it stays here.
fn remote_endpoint(
    options: &PgConnectOptions,
    url_address: Option<IpAddr>,
    environment_address: Option<&str>,
) -> Option<RemoteEndpoint> {
    if options.get_socket().is_some() || options.get_host().starts_with('/') {
        return None;
    }
    if let Some(address) = url_address {
        return (!is_loopback_address(address)).then_some(RemoteEndpoint::HostAddress);
    }
    let inherited = environment_address.and_then(|value| value.parse::<IpAddr>().ok());
    if let Some(address) = inherited {
        return (!is_loopback_address(address)).then_some(RemoteEndpoint::EnvironmentHostAddress);
    }
    (!is_loopback_host(options.get_host())).then_some(RemoteEndpoint::Host)
}

/// `true` for `localhost` or a loopback address (IPv6 in brackets or not).
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || bare.parse::<IpAddr>().is_ok_and(is_loopback_address)
}

/// `true` for a loopback address, an IPv4 one written as IPv6 (`::ffff:127.0.0.1`) included.
fn is_loopback_address(address: IpAddr) -> bool {
    address.to_canonical().is_loopback()
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    #[test]
    fn an_ipv4_loopback_written_as_ipv6_is_this_machine() {
        for (text, local) in [
            ("::ffff:127.0.0.1", true),
            ("::1", true),
            ("127.0.0.1", true),
            ("::ffff:10.0.0.5", false),
            ("2001:db8::1", false),
        ] {
            let address: IpAddr = text.parse().expect("an address");
            assert_eq!(is_loopback_address(address), local, "{text}");
        }
    }

    use super::*;

    // The URLs name a user before the host, so the host is read past it, and no password: the
    // guard never reads either, and sqlx takes a URL without one.

    /// The guard's verdict on `url` with `environment` as `PGHOSTADDR`.
    fn verdict(url: &str, environment: Option<&str>) -> Result<(), Option<RemoteEndpoint>> {
        let options = PgConnectOptions::from_str(url).expect("sqlx takes the URL");
        check_tls(url, &options, environment).map_err(|error| match error {
            TlsCheckError::WithoutTls(endpoint) => Some(endpoint),
            TlsCheckError::InvalidUrl => None,
        })
    }

    const REMOTE_HOST: Result<(), Option<RemoteEndpoint>> = Err(Some(RemoteEndpoint::Host));
    const REMOTE_ADDRESS: Result<(), Option<RemoteEndpoint>> =
        Err(Some(RemoteEndpoint::HostAddress));

    #[test]
    fn a_remote_host_needs_a_mode() {
        assert_eq!(verdict("postgres://r@db.example.com/erp", None), REMOTE_HOST);
        assert_eq!(verdict("postgres://r@10.0.0.5:5432/erp?application_name=x", None), REMOTE_HOST);
        assert_eq!(verdict("postgres://r@localhost/erp?host=db.example.com", None), REMOTE_HOST);
    }

    #[test]
    fn any_mode_named_in_the_query_is_the_operators_choice() {
        for url in [
            "postgres://r@db.example.com/erp?sslmode=verify-full",
            "postgres://r@db.example.com/erp?ssl-mode=require",
            "postgres://r@db.example.com/erp?application_name=x&sslmode=disable",
            // Decoded as sqlx decodes it: `ssl%6Dode` is `sslmode`.
            "postgres://r@db.example.com/erp?ssl%6Dode=verify-full",
        ] {
            assert_eq!(verdict(url, None), Ok(()), "{url}");
        }
    }

    #[test]
    fn a_mode_only_in_the_fragment_is_not_named() {
        for url in [
            "postgres://r@db.example.com/erp#sslmode=verify-full",
            "postgres://r@db.example.com/erp#x?sslmode=require",
            "postgres://r@db.example.com/erp?application_name=x#&sslmode=require",
        ] {
            assert_eq!(verdict(url, None), REMOTE_HOST, "{url}");
        }
    }

    #[test]
    fn a_remote_hostaddr_behind_a_loopback_host_needs_a_mode() {
        for url in [
            "postgres://r@localhost/erp?hostaddr=10.0.0.5",
            "postgres://r@127.0.0.1/erp?host%61ddr=10.0.0.5",
            "postgres://r@localhost/erp?hostaddr=%31%30.0.0.5",
            "postgres://r@localhost/erp?hostaddr=127.0.0.1&hostaddr=10.0.0.5",
        ] {
            assert_eq!(verdict(url, None), REMOTE_ADDRESS, "{url}");
        }
    }

    #[test]
    fn an_inherited_remote_hostaddr_needs_a_mode() {
        let url = "postgres://r@localhost/erp";
        let expected = Err(Some(RemoteEndpoint::EnvironmentHostAddress));
        assert_eq!(verdict(url, Some("10.0.0.5")), expected);
        assert_eq!(verdict(url, Some("127.0.0.1")), Ok(()));
        // sqlx drops a value that is not an address, so the host decides.
        assert_eq!(verdict(url, Some("db.example.com")), Ok(()));
        // The URL's own address wins over the variable, as in sqlx.
        assert_eq!(verdict("postgres://r@localhost/erp?hostaddr=::1", Some("10.0.0.5")), Ok(()));
        // A socket ignores any address.
        let socket = "postgres://r@localhost/erp?host=%2Fvar%2Frun%2Fpostgresql";
        assert_eq!(verdict(socket, Some("10.0.0.5")), Ok(()));
        let named = "postgres://r@localhost/erp?sslmode=verify-full";
        assert_eq!(verdict(named, Some("10.0.0.5")), Ok(()));
    }

    #[test]
    fn this_machine_needs_no_mode() {
        for url in [
            "postgres://r@localhost/erp",
            "postgres://r@LOCALHOST:5433/erp",
            "postgres://r@127.0.0.1/erp",
            "postgres://r@[::1]:5432/erp",
            "postgres://r@localhost/erp?hostaddr=127.0.0.1",
            "postgres://r@%2Fvar%2Frun%2Fpostgresql/erp",
            "postgres://r@localhost/erp?host=/var/run/postgresql",
        ] {
            assert_eq!(verdict(url, None), Ok(()), "{url}");
        }
    }

    #[test]
    fn a_url_that_does_not_parse_is_refused() {
        let options = PgConnectOptions::new_without_pgpass();
        assert_eq!(check_tls("not a url", &options, None), Err(TlsCheckError::InvalidUrl));
    }

    #[test]
    fn the_message_names_the_source_not_a_value() {
        let error = TlsCheckError::WithoutTls(RemoteEndpoint::EnvironmentHostAddress);
        let text = error.to_string();
        assert!(text.contains("PGHOSTADDR") && text.contains("sslmode=verify-full"), "{text}");
    }
}
