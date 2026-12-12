// SPDX-License-Identifier: AGPL-3.0-only
//! [`client_address`]: the address a request is counted against (the address rate limit) and
//! that erpcraft-auth's sign-in limits see, and [`ClientAddress`], the extractor both use.
//!
//! The address is the connection's peer, unless the peer is a trusted proxy
//! (`Config::trusted_proxies`). Then `X-Forwarded-For` is read from the right, the end the
//! proxies append to: trusted addresses are stepped over, and the first address that is not
//! trusted is the client. Entries left of it were written by the client or by proxies nobody
//! vouches for, so they are never read: a forged left-most entry changes nothing. If every
//! entry is trusted, the left-most is the client (a request from inside the trusted network).
//! Anything malformed in the part read (an entry that is not a bare IP address, with a port or
//! not UTF-8, an empty entry, or more than [`MAX_FORWARDED_ENTRIES`] entries) falls back to the
//! peer, and so does a trusted peer that sent no header.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use axum::response::Response;

use super::request_id::RequestId;
use crate::app::AppState;
use crate::config::TrustedProxies;
use crate::respond::{ServerError, error_response};

/// The header proxies append the address they received a request from to.
const FORWARDED_FOR: &str = "x-forwarded-for";

/// The most `X-Forwarded-For` entries read, from the right, before the header is treated as
/// malformed: more trusted hops than any real chain of proxies has.
const MAX_FORWARDED_ENTRIES: usize = 32;

/// The separator between the entries of `X-Forwarded-For`.
const ENTRY_SEPARATOR: u8 = b',';

/// The address of the client that sent a request whose connection came from `peer`.
pub(crate) fn client_address(
    peer: IpAddr,
    headers: &HeaderMap,
    trusted: &TrustedProxies,
) -> IpAddr {
    let peer = peer.to_canonical();
    if trusted.is_empty() || !trusted.contains(peer) {
        return peer;
    }
    forwarded_client(headers, trusted).unwrap_or(peer)
}

/// The client `X-Forwarded-For` names, walking from the right past trusted addresses; `None`
/// when there is no header or the part read is malformed.
fn forwarded_client(headers: &HeaderMap, trusted: &TrustedProxies) -> Option<IpAddr> {
    let entries = headers
        .get_all(FORWARDED_FOR)
        .iter()
        .rev()
        .flat_map(|value| value.as_bytes().rsplit(|byte| *byte == ENTRY_SEPARATOR));
    let mut leftmost = None;
    for (read, entry) in entries.enumerate() {
        if read >= MAX_FORWARDED_ENTRIES {
            return None;
        }
        let address = parse_entry(entry)?;
        if !trusted.contains(address) {
            return Some(address);
        }
        leftmost = Some(address);
    }
    leftmost
}

/// One entry: a bare IPv4 or IPv6 address with optional spaces around it, in canonical form.
fn parse_entry(entry: &[u8]) -> Option<IpAddr> {
    let text = std::str::from_utf8(entry).ok()?;
    text.trim().parse::<IpAddr>().ok().map(|address| address.to_canonical())
}

/// The client's address, as [`client_address`] decides it for the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClientAddress(pub(crate) IpAddr);

impl FromRequestParts<AppState> for ClientAddress {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        match ConnectInfo::<SocketAddr>::from_request_parts(parts, state).await {
            Ok(ConnectInfo(peer)) => {
                let trusted = &state.config().trusted_proxies;
                Ok(Self(client_address(peer.ip(), &parts.headers, trusted)))
            }
            Err(_) => {
                let error = ServerError::Internal("the connection's peer address is unknown");
                Err(error_response(&error, &RequestId::of(&parts.extensions)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    const PEER: &str = "10.0.0.7";

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn proxies(text: &str) -> TrustedProxies {
        text.parse().unwrap()
    }

    /// The client of a request from `peer` carrying one `X-Forwarded-For` line per entry of
    /// `lines`, behind `trusted`.
    fn client(peer: &str, lines: &[&[u8]], trusted: &str) -> IpAddr {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(FORWARDED_FOR, HeaderValue::from_bytes(line).unwrap());
        }
        client_address(ip(peer), &headers, &proxies(trusted))
    }

    #[test]
    fn with_no_trusted_proxy_the_header_is_ignored() {
        assert_eq!(client(PEER, &[b"198.51.100.7"], ""), ip(PEER));
    }

    #[test]
    fn a_peer_that_is_not_trusted_is_the_client_whatever_it_says() {
        assert_eq!(client("203.0.113.5", &[b"198.51.100.7"], "10.0.0.0/8"), ip("203.0.113.5"));
    }

    #[test]
    fn a_forged_left_most_entry_is_never_believed() {
        let forged: &[u8] = b"203.0.113.9, 198.51.100.7";
        assert_eq!(client(PEER, &[forged], "10.0.0.0/8"), ip("198.51.100.7"));
        let garbage: &[u8] = b"not an address, 198.51.100.7";
        assert_eq!(client(PEER, &[garbage], "10.0.0.0/8"), ip("198.51.100.7"));
    }

    #[test]
    fn several_trusted_proxies_are_stepped_over_across_header_lines() {
        let chain: &[u8] = b"198.51.100.7, 10.0.0.5,10.0.0.6";
        assert_eq!(client(PEER, &[chain], "10.0.0.0/8"), ip("198.51.100.7"));
        let lines: [&[u8]; 3] = [b"203.0.113.9, 198.51.100.7", b"10.0.0.5", b"192.0.2.1"];
        assert_eq!(client(PEER, &lines, "10.0.0.0/8, 192.0.2.1"), ip("198.51.100.7"));
    }

    #[test]
    fn ipv6_and_mapped_addresses_are_walked_too() {
        let chain: &[u8] = b"2001:db9::7, 2001:db8::2";
        assert_eq!(client("2001:db8::1", &[chain], "2001:db8::/32"), ip("2001:db9::7"));
        let mapped: &[u8] = b"::ffff:198.51.100.7";
        assert_eq!(client("::ffff:10.0.0.7", &[mapped], "10.0.0.0/8"), ip("198.51.100.7"));
    }

    #[test]
    fn anything_malformed_in_the_part_read_falls_back_to_the_peer() {
        let trusted = "10.0.0.0/8";
        let bad: [&[u8]; 6] = [
            b"198.51.100.7, nonsense",
            b"198.51.100.7:4000",
            b"[2001:db9::7]",
            b"198.51.100.7,,10.0.0.5",
            b"",
            b"198.51.100.7, \xff",
        ];
        for line in bad {
            assert_eq!(client(PEER, &[line], trusted), ip(PEER), "{line:?}");
        }
        assert_eq!(client(PEER, &[], trusted), ip(PEER));
    }

    #[test]
    fn an_all_trusted_chain_names_its_left_most_entry_and_a_long_one_the_peer() {
        assert_eq!(client(PEER, &[b"10.0.0.1, 10.0.0.2"], "10.0.0.0/8"), ip("10.0.0.1"));
        let long = vec!["10.0.0.1"; MAX_FORWARDED_ENTRIES.saturating_add(1)].join(",");
        assert_eq!(client(PEER, &[long.as_bytes()], "10.0.0.0/8"), ip(PEER));
    }
}
