// SPDX-License-Identifier: AGPL-3.0-only
//! [`TrustedProxies`]: the reverse proxies whose `X-Forwarded-For` the server believes, as
//! addresses or CIDR ranges ([`IpRange`]), and the environment variable that lists them.
//!
//! The parser is our own, a few lines over the standard library's address types: `addr` or
//! `addr/prefix`, IPv4 or IPv6, nothing else. Empty by default: no proxy is trusted, and the
//! client address is always the connection's peer.

use std::net::IpAddr;
use std::str::FromStr;

use thiserror::Error;

use super::env::SettingsError;

/// Bits in an IPv4 address.
const V4_BITS: u8 = 32;

/// Bits in an IPv6 address.
const V6_BITS: u8 = 128;

/// The separator between the ranges of a list.
const LIST_SEPARATOR: char = ',';

/// The trusted proxies, comma-separated addresses or CIDR ranges.
const TRUSTED_PROXIES: &str = "ERPCRAFT_TRUSTED_PROXIES";

/// Text that is not an IP address or a CIDR range; it holds the text, which is never a secret.
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[error("{0:?} is not an IP address or a CIDR range (addr/prefix)")]
pub struct InvalidRange(pub String);

/// An IP address range: a network address and how many of its leading bits a member shares
/// with it. A single address is its own range (`/32`, `/128`). IPv4 ranges are written in IPv4:
/// an address is compared in its canonical form, so an IPv4-mapped IPv6 peer
/// (`::ffff:10.0.0.1`) is matched as `10.0.0.1`, and a mapped range is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpRange {
    network: IpAddr,
    prefix: u8,
}

impl IpRange {
    /// Whether `address` is in the range.
    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.network, address.to_canonical()) {
            (IpAddr::V4(network), IpAddr::V4(address)) => same_prefix(
                (u128::from(u32::from(network)), u128::from(u32::from(address))),
                (V4_BITS, self.prefix),
            ),
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                same_prefix((u128::from(network), u128::from(address)), (V6_BITS, self.prefix))
            }
            _ => false,
        }
    }
}

impl FromStr for IpRange {
    type Err = InvalidRange;

    fn from_str(text: &str) -> Result<Self, InvalidRange> {
        let invalid = || InvalidRange(text.to_owned());
        let trimmed = text.trim();
        let (address, prefix) = match trimmed.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (trimmed, None),
        };
        let network: IpAddr = address.parse().map_err(|_| invalid())?;
        if network.to_canonical() != network {
            return Err(invalid());
        }
        let bits = match network {
            IpAddr::V4(_) => V4_BITS,
            IpAddr::V6(_) => V6_BITS,
        };
        let prefix = match prefix {
            None => bits,
            Some(digits) => {
                prefix_of(digits).filter(|prefix| *prefix <= bits).ok_or_else(invalid)?
            }
        };
        Ok(Self { network, prefix })
    }
}

/// A prefix length written in decimal digits only.
fn prefix_of(digits: &str) -> Option<u8> {
    let digits_only = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    digits.parse::<u8>().ok().filter(|_| digits_only)
}

/// Whether `left` and `right`, addresses of `bits` bits, share their first `prefix` bits.
fn same_prefix((left, right): (u128, u128), (bits, prefix): (u8, u8)) -> bool {
    let host_bits = u32::from(bits.saturating_sub(prefix));
    // Shifting a u128 by 128 is out of range: a zero prefix keeps nothing, so all match.
    let network = |address: u128| address.checked_shr(host_bits).unwrap_or(0);
    network(left) == network(right)
}

/// The reverse proxies the server trusts to tell it the client's address. Empty by default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies {
    ranges: Vec<IpRange>,
}

impl TrustedProxies {
    /// The proxies in `ranges`.
    pub fn new(ranges: Vec<IpRange>) -> Self {
        Self { ranges }
    }

    /// Whether no proxy is trusted.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Whether `address` is a trusted proxy's.
    pub fn contains(&self, address: IpAddr) -> bool {
        self.ranges.iter().any(|range| range.contains(address))
    }

    /// Sets the list from `ERPCRAFT_TRUSTED_PROXIES` (read through `lookup`, which gives a
    /// variable's value by name), when it is set: comma-separated addresses or CIDR ranges,
    /// `10.0.0.0/8, 2001:db8::/32`. Unset, the list stays as it is.
    ///
    /// # Errors
    /// [`SettingsError::InvalidProxies`] naming the variable, with the entry that is not an
    /// address or a range as its cause.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        if let Some(text) = lookup(TRUSTED_PROXIES) {
            *self = text.parse().map_err(|source| SettingsError::InvalidProxies {
                variable: TRUSTED_PROXIES,
                source,
            })?;
        }
        Ok(())
    }
}

impl FromStr for TrustedProxies {
    type Err = InvalidRange;

    /// A comma-separated list of addresses or CIDR ranges; empty entries are skipped, so an
    /// empty text is an empty list.
    fn from_str(text: &str) -> Result<Self, InvalidRange> {
        let entries = text.split(LIST_SEPARATOR).filter(|entry| !entry.trim().is_empty());
        let ranges = entries.map(str::parse).collect::<Result<Vec<IpRange>, _>>()?;
        Ok(Self { ranges })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn range(text: &str) -> IpRange {
        text.parse().unwrap()
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn a_range_holds_the_addresses_that_share_its_prefix() {
        let private = range("10.0.0.0/8");
        assert!(private.contains(ip("10.0.0.0")) && private.contains(ip("10.255.255.255")));
        assert!(!private.contains(ip("11.0.0.0")) && !private.contains(ip("9.255.255.255")));
        let one = range("192.0.2.1");
        assert!(one.contains(ip("192.0.2.1")) && !one.contains(ip("192.0.2.2")));
        let docs = range("2001:db8::/32");
        assert!(docs.contains(ip("2001:db8:ffff::1")) && !docs.contains(ip("2001:db9::1")));
        assert!(range("0.0.0.0/0").contains(ip("203.0.113.9")));
        assert!(range("::/0").contains(ip("2001:db9::1")));
    }

    #[test]
    fn families_never_mix_and_a_mapped_peer_is_matched_as_ipv4() {
        assert!(!range("10.0.0.0/8").contains(ip("2001:db8::1")));
        assert!(!range("::/0").contains(ip("10.0.0.1")));
        assert!(range("10.0.0.0/8").contains(ip("::ffff:10.0.0.1")));
    }

    #[test]
    fn anything_but_an_address_or_addr_slash_prefix_is_refused() {
        for bad in [
            "",
            "x",
            "10.0.0.0/",
            "10.0.0.0/33",
            "10.0.0.0/+8",
            "10.0.0.0/8/8",
            "2001:db8::/129",
            "::ffff:10.0.0.0/104",
            "10.0.0.1:80",
        ] {
            assert_eq!(bad.parse::<IpRange>(), Err(InvalidRange(bad.to_owned())), "{bad:?}");
        }
    }

    #[test]
    fn a_list_is_comma_separated_and_may_be_empty() {
        let list: TrustedProxies = " 10.0.0.0/8 , 192.0.2.1,".parse().unwrap();
        assert!(list.contains(ip("10.1.2.3")) && list.contains(ip("192.0.2.1")));
        assert!(!list.contains(ip("192.0.2.2")));
        assert!("".parse::<TrustedProxies>().unwrap().is_empty());
        assert!("10.0.0.0/8, nope".parse::<TrustedProxies>().is_err());
    }

    #[test]
    fn the_variable_sets_the_list_and_is_checked() {
        let read = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> =
                pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
            let mut proxies = TrustedProxies::default();
            proxies.read_env(|name: &str| map.get(name).cloned()).map(|()| proxies)
        };
        assert!(read(&[]).unwrap().is_empty());
        let set = read(&[(TRUSTED_PROXIES, "10.0.0.0/8")]).unwrap();
        assert!(set.contains(ip("10.9.9.9")));
        let bad = read(&[(TRUSTED_PROXIES, "10.0.0.0/99")]).unwrap_err();
        let expected = SettingsError::InvalidProxies {
            variable: "ERPCRAFT_TRUSTED_PROXIES",
            source: InvalidRange("10.0.0.0/99".to_owned()),
        };
        assert_eq!(bad, expected);
        // The message names the variable only; the entry is in the cause.
        assert_eq!(bad.to_string(), "ERPCRAFT_TRUSTED_PROXIES is not valid");
    }
}
