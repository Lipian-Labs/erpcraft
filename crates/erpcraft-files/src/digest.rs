// SPDX-License-Identifier: AGPL-3.0-only
//! What content is stored under: the tenant and the SHA-256 of the bytes, never the file name.
//!
//! [`ContentKey::path`] is `tenants/<tenant id>/sha256/<first two hex digits>/<64 hex digits>`.
//! The tenant comes first, so content is never shared across tenants; within a tenant, files
//! with the same bytes share one stored copy. The two-digit level keeps any one folder of the
//! local back end small. The database checks every row's `storage_key` is exactly this path
//! (`attachment_storage_key_from_digest` in `20261215100000_attachments.sql`), so a change to
//! the scheme needs a migration.

use std::fmt;

use erpcraft_auth::TenantId;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Number of hex digits in a SHA-256 digest.
pub const SHA256_HEX_LENGTH: usize = 64;

/// The text a digest held was not 64 lower-case hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("not a SHA-256 digest of 64 lower-case hex digits")]
pub struct DigestError;

/// The SHA-256 of some content, as 64 lower-case hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Sha256Digest(String);

impl Sha256Digest {
    /// The digest of `content`. Hashing 25 MiB takes tens of milliseconds, so async callers run
    /// it on a blocking thread.
    pub fn of(content: &[u8]) -> Self {
        let bytes: [u8; 32] = Sha256::digest(content).into();
        Self(hex::encode(bytes))
    }

    /// A digest read back from storage or the database.
    ///
    /// # Errors
    /// [`DigestError`] unless `text` is 64 lower-case hex digits.
    pub fn parse(text: &str) -> Result<Self, DigestError> {
        let is_hex = text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if text.len() == SHA256_HEX_LENGTH && is_hex {
            Ok(Self(text.to_owned()))
        } else {
            Err(DigestError)
        }
    }

    /// The 64 hex digits.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where one tenant's copy of some content is stored.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentKey {
    /// The tenant the content belongs to.
    pub tenant: TenantId,
    /// The content's digest.
    pub digest: Sha256Digest,
}

impl ContentKey {
    /// The key of `digest` for `tenant`.
    pub fn new(tenant: TenantId, digest: Sha256Digest) -> Self {
        Self { tenant, digest }
    }

    /// The path in the store: `tenants/<tenant id>/sha256/<first two digits>/<digest>`.
    pub fn path(&self) -> String {
        let digest = self.digest.as_str();
        // A parsed digest always has 64 ASCII digits; `get` keeps this panic-free regardless.
        let fan_out = digest.get(..2).unwrap_or(digest);
        format!("tenants/{}/sha256/{fan_out}/{digest}", self.tenant.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_the_empty_input_as_sha256_does() {
        // FIPS 180-4's well-known digest of zero bytes.
        let expected = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(Sha256Digest::of(b"").as_str(), expected);
    }

    #[test]
    fn digests_abc_as_the_standard_example_does() {
        // FIPS 180-4, appendix B.1.
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(Sha256Digest::of(b"abc").as_str(), expected);
    }

    #[test]
    fn parses_only_64_lower_case_hex_digits() {
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(Sha256Digest::parse(good).unwrap().as_str(), good);
        let short = good[1..].to_owned();
        let upper = good.to_uppercase();
        let not_hex = format!("{short}g");
        for bad in [short.as_str(), upper.as_str(), not_hex.as_str(), ""] {
            assert_eq!(Sha256Digest::parse(bad), Err(DigestError), "{bad}");
        }
    }

    #[test]
    fn keys_start_with_the_tenant_and_never_hold_a_file_name() {
        let digest = Sha256Digest::of(b"abc");
        let key = ContentKey::new(TenantId(7), digest);
        assert_eq!(
            key.path(),
            "tenants/7/sha256/ba/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn the_same_content_has_different_keys_in_different_tenants() {
        let digest = Sha256Digest::of(b"same bytes");
        let one = ContentKey::new(TenantId(1), digest.clone());
        let two = ContentKey::new(TenantId(2), digest);
        assert_ne!(one.path(), two.path());
    }
}
