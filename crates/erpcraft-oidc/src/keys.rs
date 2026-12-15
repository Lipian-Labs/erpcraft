// SPDX-License-Identifier: AGPL-3.0-only
//! The keys a provider publishes (a JSON Web Key Set, RFC 7517), and which of them may check a
//! token: the one the token names, if its type, curve and stated use fit the token's algorithm.
//! Keys this crate can't use (symmetric ones, other curves, encryption keys) are passed over,
//! so one odd key does not lose the others.

use jsonwebtoken::{Algorithm, DecodingKey};
use serde::Deserialize;
use serde_json::Value;

use crate::error::{OidcError, Resource, TokenRefusal};

/// Bytes of an uncompressed point on P-256: a marker byte and two numbers of 32.
const P256_POINT_BYTES: usize = 65;
/// Bytes of an uncompressed point on P-384: a marker byte and two numbers of 48.
const P384_POINT_BYTES: usize = 97;

/// The set as published, its keys read one by one.
#[derive(Deserialize)]
struct PublishedSet {
    keys: Vec<Value>,
}

/// One key as published.
#[derive(Deserialize)]
struct PublishedKey {
    kty: String,
    kid: Option<String>,
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    key_ops: Option<Vec<String>>,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

/// The types of key that can check an allowed algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyType {
    Rsa,
    P256,
    P384,
}

/// A key that can check signatures.
struct PublicKey {
    id: String,
    key_type: KeyType,
    /// The one algorithm the provider says the key is for, if it says.
    algorithm: Option<String>,
    key: DecodingKey,
}

/// A provider's usable keys.
pub(crate) struct KeySet(Vec<PublicKey>);

impl KeySet {
    /// The usable keys of the set in `body`.
    pub(crate) fn read(body: &[u8]) -> Result<Self, OidcError> {
        let published: PublishedSet = serde_json::from_slice(body)
            .map_err(|source| OidcError::NotUnderstood { resource: Resource::Keys, source })?;
        Ok(Self(published.keys.into_iter().filter_map(usable_key).collect()))
    }

    /// Whether a key has the id `id`.
    pub(crate) fn has(&self, id: &str) -> bool {
        self.0.iter().any(|key| key.id == id)
    }

    /// The key with the id `id`, if it is one for `algorithm`.
    ///
    /// # Errors
    /// [`TokenRefusal::UnknownKey`], or [`TokenRefusal::KeyMismatch`] when every key with the id
    /// is of another type or for another algorithm.
    pub(crate) fn find(
        &self,
        id: &str,
        algorithm: Algorithm,
    ) -> Result<&DecodingKey, TokenRefusal> {
        if !self.has(id) {
            return Err(TokenRefusal::UnknownKey);
        }
        self.0
            .iter()
            .find(|key| key.id == id && key.is_for(algorithm))
            .map(|key| &key.key)
            .ok_or(TokenRefusal::KeyMismatch)
    }
}

impl PublicKey {
    fn is_for(&self, algorithm: Algorithm) -> bool {
        let Some((key_type, name)) = allowed(algorithm) else {
            return false;
        };
        self.key_type == key_type && self.algorithm.as_deref().is_none_or(|stated| stated == name)
    }
}

/// The allow-list: the type of key each allowed algorithm needs, and the algorithm's name.
fn allowed(algorithm: Algorithm) -> Option<(KeyType, &'static str)> {
    match algorithm {
        Algorithm::RS256 => Some((KeyType::Rsa, "RS256")),
        Algorithm::PS256 => Some((KeyType::Rsa, "PS256")),
        Algorithm::ES256 => Some((KeyType::P256, "ES256")),
        Algorithm::ES384 => Some((KeyType::P384, "ES384")),
        _ => None,
    }
}

/// Whether a token signed with `algorithm` is looked at at all.
pub(crate) fn is_allowed(algorithm: Algorithm) -> bool {
    allowed(algorithm).is_some()
}

/// `value` as a key that checks signatures and can be named, or `None`.
fn usable_key(value: Value) -> Option<PublicKey> {
    let published: PublishedKey = serde_json::from_value(value).ok()?;
    let for_signatures = published.usage.as_deref().is_none_or(|usage| usage == "sig");
    let may_verify =
        published.key_ops.as_ref().is_none_or(|ops| ops.iter().any(|op| op == "verify"));
    if !for_signatures || !may_verify {
        return None;
    }
    let (key_type, key) = match (published.kty.as_str(), published.crv.as_deref()) {
        ("RSA", _) => (KeyType::Rsa, rsa_key(&published)?),
        ("EC", Some("P-256")) => (KeyType::P256, ec_key(&published, P256_POINT_BYTES)?),
        ("EC", Some("P-384")) => (KeyType::P384, ec_key(&published, P384_POINT_BYTES)?),
        _ => return None,
    };
    Some(PublicKey { id: published.kid?, key_type, algorithm: published.alg, key })
}

fn rsa_key(published: &PublishedKey) -> Option<DecodingKey> {
    DecodingKey::from_rsa_components(published.n.as_deref()?, published.e.as_deref()?).ok()
}

/// An elliptic curve key whose point has the curve's size.
fn ec_key(published: &PublishedKey, point_bytes: usize) -> Option<DecodingKey> {
    let key =
        DecodingKey::from_ec_components(published.x.as_deref()?, published.y.as_deref()?).ok()?;
    let is_whole = key.try_get_as_bytes().is_ok_and(|point| point.len() == point_bytes);
    is_whole.then_some(key)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 32 and 48 zero bytes in base64url: a number of the right size (no point is checked here;
    /// ring refuses one that is not on the curve when a signature is checked).
    const ZEROS_32: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const ZEROS_48: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn read(keys: Value) -> KeySet {
        KeySet::read(&serde_json::to_vec(&json!({ "keys": keys })).unwrap()).unwrap()
    }

    fn refusal(set: &KeySet, id: &str, algorithm: Algorithm) -> Option<TokenRefusal> {
        set.find(id, algorithm).err()
    }

    #[test]
    fn a_key_is_found_by_its_id_for_the_algorithms_of_its_type_only() {
        let set = read(json!([
            { "kty": "RSA", "kid": "r", "use": "sig", "n": "AQAB", "e": "AQAB" },
            { "kty": "EC", "kid": "p256", "crv": "P-256", "x": ZEROS_32, "y": ZEROS_32 },
            { "kty": "EC", "kid": "p384", "crv": "P-384", "x": ZEROS_48, "y": ZEROS_48 },
        ]));
        let algorithms = [Algorithm::RS256, Algorithm::PS256, Algorithm::ES256, Algorithm::ES384];
        for (id, fits) in [
            ("r", [true, true, false, false]),
            ("p256", [false, false, true, false]),
            ("p384", [false, false, false, true]),
        ] {
            for (algorithm, fits) in algorithms.into_iter().zip(fits) {
                let expected = (!fits).then_some(TokenRefusal::KeyMismatch);
                assert_eq!(refusal(&set, id, algorithm), expected, "{id} {algorithm:?}");
            }
        }
        assert_eq!(refusal(&set, "other", Algorithm::RS256), Some(TokenRefusal::UnknownKey));
    }

    #[test]
    fn a_key_stated_for_one_algorithm_checks_no_other() {
        let set =
            read(json!([{ "kty": "RSA", "kid": "r", "alg": "RS256", "n": "AQAB", "e": "AQAB" }]));
        assert_eq!(refusal(&set, "r", Algorithm::RS256), None);
        assert_eq!(refusal(&set, "r", Algorithm::PS256), Some(TokenRefusal::KeyMismatch));
    }

    #[test]
    fn keys_that_cannot_check_a_signature_are_passed_over() {
        let set = read(json!([
            { "kty": "oct", "kid": "secret", "k": "c2VjcmV0" },
            { "kty": "RSA", "kid": "for-encryption", "use": "enc", "n": "AQAB", "e": "AQAB" },
            { "kty": "RSA", "kid": "signs", "key_ops": ["sign"], "n": "AQAB", "e": "AQAB" },
            { "kty": "EC", "kid": "short", "crv": "P-256", "x": "AQAB", "y": "AQAB" },
            { "kty": "EC", "kid": "curve", "crv": "secp256k1", "x": ZEROS_32, "y": ZEROS_32 },
            { "kty": "RSA", "n": "AQAB", "e": "AQAB" },
            "not a key",
            { "kty": "RSA", "kid": "good", "n": "AQAB", "e": "AQAB" },
        ]));
        for id in ["secret", "for-encryption", "signs", "short", "curve"] {
            assert!(!set.has(id), "{id}");
        }
        assert!(set.has("good"));
    }

    #[test]
    fn only_four_algorithms_are_allowed() {
        for algorithm in [
            Algorithm::HS256,
            Algorithm::HS384,
            Algorithm::HS512,
            Algorithm::RS384,
            Algorithm::RS512,
            Algorithm::PS384,
            Algorithm::PS512,
            Algorithm::EdDSA,
        ] {
            assert!(!is_allowed(algorithm), "{algorithm:?}");
        }
    }
}
