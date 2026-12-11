// SPDX-License-Identifier: AGPL-3.0-only
//! The S3 back end against a real S3-compatible service (AWS, MinIO, a NAS's S3 service), opt-in.
//!
//! It runs only when every one of these is set, and otherwise says it was skipped and passes:
//!
//! - `ERPCRAFT_TEST_S3_ENDPOINT`: the service's URL (`https://nas.lan:9000`);
//! - `ERPCRAFT_TEST_S3_BUCKET`: a bucket the key may write to;
//! - `ERPCRAFT_TEST_S3_ACCESS_KEY_ID` and `ERPCRAFT_TEST_S3_SECRET_ACCESS_KEY`;
//! - `ERPCRAFT_TEST_S3_REGION`: optional, `us-east-1` when unset.
//!
//! `ERPCRAFT_TEST_S3_ALLOW_HTTP=1` allows a plain `http://` endpoint and a certificate that does
//! not verify (a self-signed one on a LAN); without it only verified HTTPS is used. Addressing is
//! path-style, which self-hosted services need. The test writes under a random key prefix and
//! deletes what it wrote; it never prints the credentials. CI does not set these, so CI runs the
//! in-memory test of the same calls (`the_object_store_interface_round_trips_in_memory`).

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use erpcraft_auth::TenantId;
use erpcraft_files::{
    ContentKey, ContentStore, ObjectContentStore, S3Config, S3Credentials, Sha256Digest,
    StorageError,
};

const ENDPOINT: &str = "ERPCRAFT_TEST_S3_ENDPOINT";
const BUCKET: &str = "ERPCRAFT_TEST_S3_BUCKET";
const REGION: &str = "ERPCRAFT_TEST_S3_REGION";
const ACCESS_KEY_ID: &str = "ERPCRAFT_TEST_S3_ACCESS_KEY_ID";
const SECRET_ACCESS_KEY: &str = "ERPCRAFT_TEST_S3_SECRET_ACCESS_KEY";
const ALLOW_HTTP: &str = "ERPCRAFT_TEST_S3_ALLOW_HTTP";
const DEFAULT_REGION: &str = "us-east-1";

/// The configuration from the environment, or the names of the variables missing.
fn config_from_env() -> Result<S3Config, Vec<&'static str>> {
    let read = |name: &'static str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let required = [ENDPOINT, BUCKET, ACCESS_KEY_ID, SECRET_ACCESS_KEY];
    let missing: Vec<&'static str> =
        required.into_iter().filter(|name| read(name).is_none()).collect();
    let (Some(endpoint), Some(bucket), Some(access_key_id), Some(secret_access_key)) =
        (read(ENDPOINT), read(BUCKET), read(ACCESS_KEY_ID), read(SECRET_ACCESS_KEY))
    else {
        return Err(missing);
    };
    let region = read(REGION).unwrap_or_else(|| DEFAULT_REGION.to_owned());
    let credentials = S3Credentials { access_key_id, secret_access_key };
    let mut config = S3Config::new(&bucket, &region, credentials);
    let insecure = read(ALLOW_HTTP).as_deref() == Some("1");
    config.endpoint = Some(endpoint);
    config.allow_http = insecure;
    config.allow_invalid_certificates = insecure;
    config.key_prefix = Some(random_prefix());
    Ok(config)
}

/// `erpcraft-test/<process id>-<nanoseconds>`: no two runs share it.
fn random_prefix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    format!("erpcraft-test/{}-{nanos}", std::process::id())
}

#[tokio::test]
async fn the_s3_back_end_stores_reads_and_deletes_on_a_real_service() {
    let config = match config_from_env() {
        Ok(config) => config,
        Err(missing) => {
            eprintln!("skipped: no S3 service configured ({} not set)", missing.join(", "));
            return;
        }
    };
    let store = ObjectContentStore::s3(&config).expect("the S3 configuration is accepted");
    let content = Bytes::from_static(b"%PDF-1.7 a drawing for the S3 test");
    let key = ContentKey::new(TenantId(1), Sha256Digest::of(&content));

    let outcome = round_trip(&store, &key, &content).await;
    // Clean up whatever happened, then report.
    let cleanup = store.delete(&key).await;
    outcome.unwrap();
    cleanup.expect("delete the test object");
    assert!(!store.exists(&key).await.expect("exists after cleanup"));
}

/// Put, exists, get (same bytes), delete, exists again; the first failure, by step.
async fn round_trip(
    store: &ObjectContentStore,
    key: &ContentKey,
    content: &Bytes,
) -> Result<(), String> {
    let step = |name: &'static str| move |error: StorageError| format!("{name}: {error:?}");
    store.put(key, content.clone()).await.map_err(step("put"))?;
    if !store.exists(key).await.map_err(step("exists"))? {
        return Err("exists: false right after put".to_owned());
    }
    let read = store.get(key).await.map_err(step("get"))?;
    if read != content {
        return Err("get: the bytes differ from those put".to_owned());
    }
    store.delete(key).await.map_err(step("delete"))?;
    if store.exists(key).await.map_err(step("exists after delete"))? {
        return Err("exists: true after delete".to_owned());
    }
    Ok(())
}
