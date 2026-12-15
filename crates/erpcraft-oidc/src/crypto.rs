// SPDX-License-Identifier: AGPL-3.0-only
//! The cryptography, all of it `ring`'s: the signature back end `jsonwebtoken` is given, and the
//! PKCE challenge.
//!
//! `jsonwebtoken` finds its back end in one place for the whole process. [`install`] puts this
//! one there; calling it again changes nothing, and it fails only if somebody else's came first.
//! The back end verifies four algorithms and signs with none.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::crypto::{CryptoProvider, JwtSigner, JwtVerifier, KeyUtils};
use jsonwebtoken::errors::{ErrorKind, Result};
use jsonwebtoken::jwk::{EllipticCurve, ThumbprintHash};
use jsonwebtoken::signature::{Error as SignatureError, Verifier};
use jsonwebtoken::{Algorithm, DecodingKey, DecodingKeyKind, EncodingKey};
use ring::digest::{SHA256, digest};
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, ECDSA_P384_SHA384_FIXED, RSA_PKCS1_2048_8192_SHA256,
    RSA_PSS_2048_8192_SHA256, RsaParameters, RsaPublicKeyComponents, UnparsedPublicKey,
    VerificationAlgorithm,
};

use crate::error::OidcError;

/// The back end. Every function returns an error for what it does not do: `jsonwebtoken`'s own
/// placeholders panic.
static RING: CryptoProvider = CryptoProvider {
    signer_factory: no_signer,
    verifier_factory: verifier,
    key_utils: KeyUtils {
        rsa_pub_components_from_private_key: no_rsa_components,
        rsa_pub_components_from_public_key: no_rsa_components,
        ec_pub_components_from_private_key: no_ec_components,
        ed_pub_components_from_private_key: no_ed_components,
        compute_digest: no_digest,
    },
};

/// Makes [`RING`] this process's back end, if it is not already.
///
/// # Errors
/// [`OidcError::SignaturesTaken`] if another back end was installed first.
pub(crate) fn install() -> std::result::Result<(), OidcError> {
    if RING.install_default().is_ok() {
        return Ok(());
    }
    let is_ours =
        CryptoProvider::try_get_default().is_some_and(|installed| std::ptr::eq(installed, &RING));
    if is_ours { Ok(()) } else { Err(OidcError::SignaturesTaken) }
}

/// The PKCE challenge of `verifier` by the `S256` method (RFC 7636, section 4.2).
pub(crate) fn code_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()))
}

fn no_signer(_: &Algorithm, _: &EncodingKey) -> Result<Box<dyn JwtSigner>> {
    Err(ErrorKind::UnsupportedAlgorithm.into())
}

fn no_rsa_components(_: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    Err(ErrorKind::UnsupportedAlgorithm.into())
}

fn no_ec_components(_: &[u8], _: Algorithm) -> Result<(EllipticCurve, Vec<u8>, Vec<u8>)> {
    Err(ErrorKind::UnsupportedAlgorithm.into())
}

fn no_ed_components(_: &[u8], _: &EllipticCurve) -> Result<Vec<u8>> {
    Err(ErrorKind::UnsupportedAlgorithm.into())
}

fn no_digest(_: &[u8], _: ThumbprintHash) -> Result<Vec<u8>> {
    Err(ErrorKind::UnsupportedAlgorithm.into())
}

/// The verifier of `algorithm` with `key`, which must be of the algorithm's family.
fn verifier(algorithm: &Algorithm, key: &DecodingKey) -> Result<Box<dyn JwtVerifier>> {
    if key.family() != algorithm.family() {
        return Err(ErrorKind::InvalidAlgorithm.into());
    }
    match (algorithm, key.kind()) {
        (Algorithm::RS256, DecodingKeyKind::RsaModulusExponent { n, e }) => {
            Ok(Box::new(RsaVerifier::new(*algorithm, &RSA_PKCS1_2048_8192_SHA256, (n, e))))
        }
        (Algorithm::PS256, DecodingKeyKind::RsaModulusExponent { n, e }) => {
            Ok(Box::new(RsaVerifier::new(*algorithm, &RSA_PSS_2048_8192_SHA256, (n, e))))
        }
        (Algorithm::ES256, DecodingKeyKind::SecretOrDer(point)) => {
            Ok(Box::new(EcVerifier::new(*algorithm, &ECDSA_P256_SHA256_FIXED, point)))
        }
        (Algorithm::ES384, DecodingKeyKind::SecretOrDer(point)) => {
            Ok(Box::new(EcVerifier::new(*algorithm, &ECDSA_P384_SHA384_FIXED, point)))
        }
        _ => Err(ErrorKind::UnsupportedAlgorithm.into()),
    }
}

/// RS256 and PS256.
struct RsaVerifier {
    algorithm: Algorithm,
    parameters: &'static RsaParameters,
    key: RsaPublicKeyComponents<Vec<u8>>,
}

impl RsaVerifier {
    fn new(
        algorithm: Algorithm,
        parameters: &'static RsaParameters,
        (modulus, exponent): (&[u8], &[u8]),
    ) -> Self {
        let key = RsaPublicKeyComponents {
            n: without_leading_zeros(modulus),
            e: without_leading_zeros(exponent),
        };
        Self { algorithm, parameters, key }
    }
}

/// `number` as `ring` takes it. Some providers publish the modulus with the zero byte DER puts
/// in front of it.
fn without_leading_zeros(number: &[u8]) -> Vec<u8> {
    number.iter().copied().skip_while(|byte| *byte == 0).collect()
}

impl Verifier<Vec<u8>> for RsaVerifier {
    fn verify(
        &self,
        message: &[u8],
        signature: &Vec<u8>,
    ) -> std::result::Result<(), SignatureError> {
        self.key.verify(self.parameters, message, signature).map_err(|_| SignatureError::new())
    }
}

impl JwtVerifier for RsaVerifier {
    fn algorithm(&self) -> Algorithm {
        self.algorithm
    }
}

/// ES256 and ES384.
struct EcVerifier {
    algorithm: Algorithm,
    key: UnparsedPublicKey<Vec<u8>>,
}

impl EcVerifier {
    fn new(
        algorithm: Algorithm,
        verification: &'static dyn VerificationAlgorithm,
        point: &[u8],
    ) -> Self {
        Self { algorithm, key: UnparsedPublicKey::new(verification, point.to_vec()) }
    }
}

impl Verifier<Vec<u8>> for EcVerifier {
    fn verify(
        &self,
        message: &[u8],
        signature: &Vec<u8>,
    ) -> std::result::Result<(), SignatureError> {
        self.key.verify(message, signature).map_err(|_| SignatureError::new())
    }
}

impl JwtVerifier for EcVerifier {
    fn algorithm(&self) -> Algorithm {
        self.algorithm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_install_changes_nothing() {
        install().unwrap();
        let first = CryptoProvider::try_get_default().unwrap();
        install().unwrap();
        let second = CryptoProvider::try_get_default().unwrap();
        assert!(std::ptr::eq(first, second) && std::ptr::eq(first, &RING));
    }

    #[test]
    fn the_challenge_is_the_one_rfc_7636_works_out() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(code_challenge(verifier), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn a_key_of_another_family_and_an_hmac_key_get_no_verifier() {
        let rsa = DecodingKey::from_rsa_raw_components(&[1; 256], &[1, 0, 1]);
        let secret = DecodingKey::from_secret(b"secret").unwrap();
        for (algorithm, key) in [
            (Algorithm::ES256, &rsa),
            (Algorithm::HS256, &rsa),
            (Algorithm::RS256, &secret),
            (Algorithm::HS256, &secret),
            (Algorithm::RS512, &rsa),
        ] {
            assert!(verifier(&algorithm, key).is_err(), "{algorithm:?}");
        }
        assert!(verifier(&Algorithm::RS256, &rsa).is_ok());
    }

    #[test]
    fn leading_zeros_are_dropped_and_no_others() {
        assert_eq!(without_leading_zeros(&[0, 0, 1, 0, 2]), [1, 0, 2]);
        assert!(without_leading_zeros(&[0]).is_empty());
    }
}
