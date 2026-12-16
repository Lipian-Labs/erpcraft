// SPDX-License-Identifier: AGPL-3.0-only
//! The TLS connector given to ldap3: the directory's own CA certificates only, when it has them,
//! and the system's otherwise. Certificates and host names are always checked: nothing here can
//! turn either check off.

use native_tls::{Certificate, Protocol, TlsConnector};

use crate::error::Problem;

/// The connector for a directory whose CA certificates are `ca_pem` (PEM, one or more), or the
/// system's when `None`.
pub(crate) fn connector(ca_pem: Option<&[u8]>) -> Result<TlsConnector, Problem> {
    let mut builder = TlsConnector::builder();
    builder.min_protocol_version(Some(Protocol::Tlsv12));
    if let Some(pem) = ca_pem {
        let certificates = Certificate::stack_from_pem(pem)
            .map_err(|error| Problem::BadCertificates(error.to_string()))?;
        if certificates.is_empty() {
            return Err(Problem::BadCertificates("the file holds no certificate".to_owned()));
        }
        for certificate in certificates {
            builder.add_root_certificate(certificate);
        }
        // Only the directory's CA: a certificate a public CA issued for the name is not enough.
        builder.disable_built_in_roots(true);
    }
    builder.build().map_err(|error| Problem::BadCertificates(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_a_certificate_is_refused_before_any_connection() {
        let refused =
            [&b""[..], b"-----BEGIN CERTIFICATE-----\nnot base64\n-----END CERTIFICATE-----\n"];
        for pem in refused {
            assert!(matches!(connector(Some(pem)), Err(Problem::BadCertificates(_))), "{pem:?}");
        }
        assert!(connector(None).is_ok());
    }
}
