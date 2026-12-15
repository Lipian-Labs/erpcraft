// SPDX-License-Identifier: AGPL-3.0-only
//! Keys that sign the made-up provider's tokens. The elliptic curve keys are made when a test
//! asks for one. `ring` makes no RSA keys, so that one is written in `rsa_key.rs`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;
use ring::rand::SystemRandom;
use ring::rsa::{KeyPairComponents, PublicKeyComponents};
use ring::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair,
    EcdsaSigningAlgorithm, KeyPair, RSA_PKCS1_SHA256, RSA_PSS_SHA256, RsaEncoding, RsaKeyPair,
};
use serde_json::{Value, json};

use super::rsa_key;

/// A key with an id and the algorithm its tokens name.
pub struct TestKey {
    id: String,
    algorithm: &'static str,
    signer: Signer,
}

enum Signer {
    Ec { curve: &'static str, pair: EcdsaKeyPair },
    Rsa { padding: &'static dyn RsaEncoding, pair: RsaKeyPair },
}

impl TestKey {
    /// A new key on P-256.
    pub fn es256(id: &str) -> Self {
        Self::ec(id, ("ES256", "P-256"), &ECDSA_P256_SHA256_FIXED_SIGNING)
    }

    /// A new key on P-384.
    pub fn es384(id: &str) -> Self {
        Self::ec(id, ("ES384", "P-384"), &ECDSA_P384_SHA384_FIXED_SIGNING)
    }

    /// The RSA key, signing as RS256 does.
    pub fn rs256(id: &str) -> Self {
        Self::rsa(id, "RS256", &RSA_PKCS1_SHA256)
    }

    /// The RSA key, signing as PS256 does.
    pub fn ps256(id: &str) -> Self {
        Self::rsa(id, "PS256", &RSA_PSS_SHA256)
    }

    fn ec(
        id: &str,
        (algorithm, curve): (&'static str, &'static str),
        signing: &'static EcdsaSigningAlgorithm,
    ) -> Self {
        let random = SystemRandom::new();
        let document = EcdsaKeyPair::generate_pkcs8(signing, &random).expect("make a key");
        let pair =
            EcdsaKeyPair::from_pkcs8(signing, document.as_ref(), &random).expect("read the key");
        Self { id: id.to_owned(), algorithm, signer: Signer::Ec { curve, pair } }
    }

    fn rsa(id: &str, algorithm: &'static str, padding: &'static dyn RsaEncoding) -> Self {
        let part = |text: &str| URL_SAFE_NO_PAD.decode(text).expect("a part in base64url");
        let pair = RsaKeyPair::from_components(&KeyPairComponents {
            public_key: PublicKeyComponents { n: part(rsa_key::N), e: part(rsa_key::E) },
            d: part(rsa_key::D),
            p: part(rsa_key::P),
            q: part(rsa_key::Q),
            dP: part(rsa_key::DP),
            dQ: part(rsa_key::DQ),
            qInv: part(rsa_key::QINV),
        })
        .expect("a whole RSA key");
        Self { id: id.to_owned(), algorithm, signer: Signer::Rsa { padding, pair } }
    }

    /// The key as a provider publishes it.
    pub fn published(&self) -> Value {
        match &self.signer {
            Signer::Ec { curve, pair } => {
                let (x, y) = halves(pair.public_key().as_ref());
                json!({ "kty": "EC", "use": "sig", "kid": self.id, "crv": curve, "x": x, "y": y })
            }
            Signer::Rsa { .. } => json!({
                "kty": "RSA", "use": "sig", "kid": self.id, "n": rsa_key::N, "e": rsa_key::E,
            }),
        }
    }

    /// A token of `claims` with the usual header.
    pub fn token(&self, claims: &Value) -> String {
        let header = json!({ "typ": "JWT", "alg": self.algorithm, "kid": self.id });
        self.token_with_header(&header, claims)
    }

    /// A token of `claims` with `header`, signed by this key whatever the header says.
    pub fn token_with_header(&self, header: &Value, claims: &Value) -> String {
        let message = format!("{}.{}", encoded(header), encoded(claims));
        let signature = URL_SAFE_NO_PAD.encode(self.sign(message.as_bytes()));
        format!("{message}.{signature}")
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        let random = SystemRandom::new();
        match &self.signer {
            Signer::Ec { pair, .. } => pair.sign(&random, message).expect("sign").as_ref().to_vec(),
            Signer::Rsa { padding, pair } => {
                let mut signature = vec![0; pair.public().modulus_len()];
                pair.sign(*padding, &random, message, &mut signature).expect("sign");
                signature
            }
        }
    }
}

/// A token of `claims` under an HMAC with `secret`, naming the key `id`.
pub fn hmac_token((id, secret): (&str, &[u8]), claims: &Value) -> String {
    let header = json!({ "typ": "JWT", "alg": "HS256", "kid": id });
    let message = format!("{}.{}", encoded(&header), encoded(claims));
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), message.as_bytes());
    format!("{message}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
}

/// `value` as a part of a token.
pub fn encoded(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

/// The two numbers of an uncompressed point, in base64url.
fn halves(point: &[u8]) -> (String, String) {
    let numbers = &point[1..];
    let (x, y) = numbers.split_at(numbers.len().div_euclid(2));
    (URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y))
}
