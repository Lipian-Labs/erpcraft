// SPDX-License-Identifier: AGPL-3.0-only
//! The configuration of the S3-compatible back end. The deployment passes it in (from its own
//! settings or secrets store); nothing here reads the environment or holds a default key.
//! `Debug` never shows the credentials.

use std::fmt;

/// An access key pair. `Debug` prints neither half.
#[derive(Clone)]
pub struct S3Credentials {
    /// The access key id.
    pub access_key_id: String,
    /// The secret access key.
    pub secret_access_key: String,
}

impl fmt::Debug for S3Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("S3Credentials { <redacted> }")
    }
}

/// Where and how to reach an S3-compatible bucket (AWS S3, MinIO, Ceph, a NAS's S3 service).
#[derive(Debug, Clone)]
pub struct S3Config {
    /// The bucket.
    pub bucket: String,
    /// The region (`us-east-1` for most services that are not AWS).
    pub region: String,
    /// The service's URL, for anything but AWS (`https://nas.example:9000`); `None` for AWS.
    pub endpoint: Option<String>,
    /// The key pair.
    pub credentials: S3Credentials,
    /// Every key starts with this path (`erpcraft/production`), so one bucket can serve several
    /// deployments or tests; `None` for the bucket's root.
    pub key_prefix: Option<String>,
    /// Address the bucket in the host name (`bucket.host/key`) rather than the path
    /// (`host/bucket/key`). AWS takes both; most self-hosted services need the path, so `false`
    /// is the default to choose.
    pub virtual_hosted_style: bool,
    /// Allow a plain `http://` endpoint. Only for a trusted network: anyone on the way can read
    /// the files. Off unless the deployment turns it on.
    pub allow_http: bool,
    /// Accept a certificate that does not verify (a self-signed one on a LAN). Off unless the
    /// deployment turns it on.
    pub allow_invalid_certificates: bool,
}

impl S3Config {
    /// A configuration for `bucket` in `region` with path-style addressing, verified HTTPS and
    /// no key prefix.
    pub fn new(bucket: &str, region: &str, credentials: S3Credentials) -> Self {
        Self {
            bucket: bucket.to_owned(),
            region: region.to_owned(),
            endpoint: None,
            credentials,
            key_prefix: None,
            virtual_hosted_style: false,
            allow_http: false,
            allow_invalid_certificates: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_shows_the_keys() {
        let credentials = S3Credentials {
            access_key_id: "AKIDEXAMPLEKEYID".to_owned(),
            secret_access_key: "very-secret-example-value".to_owned(),
        };
        let config = S3Config::new("bucket", "us-east-1", credentials);
        let printed = format!("{config:?}");
        assert!(!printed.contains("AKIDEXAMPLEKEYID"), "{printed}");
        assert!(!printed.contains("very-secret-example-value"), "{printed}");
        assert!(printed.contains("bucket"), "{printed}");
    }

    #[test]
    fn defaults_to_path_style_verified_https() {
        let credentials =
            S3Credentials { access_key_id: "id".to_owned(), secret_access_key: "s".to_owned() };
        let config = S3Config::new("bucket", "us-east-1", credentials);
        assert!(!config.virtual_hosted_style && !config.allow_http);
        assert!(!config.allow_invalid_certificates);
    }
}
