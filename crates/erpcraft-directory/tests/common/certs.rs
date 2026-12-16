// SPDX-License-Identifier: AGPL-3.0-only
//! The fake directory's certificates, made when it starts: a CA of its own (an elliptic curve
//! key made then, so no two fakes share one) and a server certificate for `localhost` only,
//! signed by that CA, over the fixed RSA key in `rsa_key.rs`.

use std::sync::atomic::{AtomicU32, Ordering};

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use tokio_native_tls::native_tls::{Identity, TlsAcceptor};

use super::rsa_key;

/// A CA and the TLS acceptor whose certificate it signed.
pub struct Certificates {
    /// The CA certificate, PEM.
    pub ca_pem: Vec<u8>,
    /// The server side of TLS, with the `localhost` certificate.
    pub acceptor: TlsAcceptor,
}

/// How many CAs were made in this process, so each has a name of its own.
static MADE: AtomicU32 = AtomicU32::new(0);

/// A new CA, and a server certificate for `localhost` it signed.
pub fn make() -> Certificates {
    let (ca_params, ca_key) = ca("ERPCraft fake directory CA");
    let ca_pem = ca_params.self_signed(&ca_key).expect("the CA signs itself").pem().into_bytes();
    let issuer = Issuer::new(ca_params, ca_key);
    let server_key = KeyPair::from_pem(rsa_key::PEM).expect("the fixed RSA key reads");
    let mut params = CertificateParams::new(vec!["localhost".to_owned()]).expect("a DNS name");
    params.distinguished_name.push(DnType::CommonName, "localhost");
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let server = params.signed_by(&server_key, &issuer).expect("the CA signs the server");
    let identity = Identity::from_pkcs8(server.pem().as_bytes(), rsa_key::PEM.as_bytes())
        .expect("the server's identity");
    let acceptor = TlsAcceptor::new(identity).expect("a TLS acceptor");
    Certificates { ca_pem, acceptor }
}

/// A CA that signed nothing the fake directory shows: trusting it trusts no fake.
pub fn untrusted_ca_pem() -> Vec<u8> {
    let (params, key) = ca("ERPCraft untrusted CA");
    params.self_signed(&key).expect("the CA signs itself").pem().into_bytes()
}

fn ca(name: &str) -> (CertificateParams, KeyPair) {
    let key = KeyPair::generate().expect("a CA key");
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("no names");
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    params.distinguished_name.push(DnType::CommonName, format!("{name} {number}"));
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    (params, key)
}
