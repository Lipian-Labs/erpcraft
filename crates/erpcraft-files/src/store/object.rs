// SPDX-License-Identifier: AGPL-3.0-only
//! [`ObjectContentStore`]: [`ContentStore`] over the `object_store` crate (Apache-2.0 OR MIT),
//! which gives one interface to a local folder, S3-compatible storage and memory.
//!
//! - **Local folder**: `object_store`'s `LocalFileSystem` with fsync on, so a put writes a staging
//!   file next to the target, flushes it, renames it into place and flushes the folder (on Unix;
//!   Windows cannot flush a folder): a crash leaves the old state or the whole new file, never
//!   part of one, which is the crash-safety rule for files.
//! - **S3**: `object_store`'s `AmazonS3`, signed with `ring` and spoken over the platform's TLS
//!   (`native-tls`), so `aws-lc-rs`, whose `aws-lc-sys` carries the OpenSSL licence `deny.toml`
//!   does not allow, stays out of the build. A put is one request, atomic on the service's side.
//! - **Memory**: for tests only; it is not shared between servers, so never for a deployment.
//!
//! `Debug` shows the store's own description (a folder URL, or `AmazonS3(<bucket>)`), never the
//! credentials inside the S3 client.

use std::fmt;
use std::path::Path as FsPath;
use std::sync::Arc;

use bytes::Bytes;
use object_store::aws::AmazonS3Builder;
use object_store::local::LocalFileSystem;
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::prefix::PrefixStore;
use object_store::{ClientOptions, ObjectStore, ObjectStoreExt, PutPayload};

use crate::digest::ContentKey;
use crate::store::{ContentStore, S3Config, StorageError};

/// Content storage over an `object_store` back end.
#[derive(Clone)]
pub struct ObjectContentStore {
    inner: Arc<dyn ObjectStore>,
}

impl fmt::Debug for ObjectContentStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectContentStore({})", self.inner)
    }
}

impl ObjectContentStore {
    /// A store in the folder `root`, created if missing. The folder must be one every server
    /// reaches (a network share or a mounted volume), never a container's own disk. Call it at
    /// start-up: creating the folder blocks.
    ///
    /// # Errors
    /// [`StorageError::Folder`] if the folder cannot be created, [`StorageError::Config`] if it
    /// cannot be opened.
    pub fn local(root: &FsPath) -> Result<Self, StorageError> {
        std::fs::create_dir_all(root).map_err(StorageError::Folder)?;
        let store = LocalFileSystem::new_with_prefix(root).map_err(StorageError::Config)?;
        Ok(Self { inner: Arc::new(store.with_fsync(true)) })
    }

    /// A store in an S3-compatible bucket.
    ///
    /// # Errors
    /// [`StorageError::Config`] if the configuration is refused (no bucket, a bad endpoint or
    /// key prefix). Nothing is sent to the service until the first operation.
    pub fn s3(config: &S3Config) -> Result<Self, StorageError> {
        let options =
            ClientOptions::new().with_allow_invalid_certificates(config.allow_invalid_certificates);
        let mut builder = AmazonS3Builder::new()
            .with_client_options(options)
            .with_bucket_name(&config.bucket)
            .with_region(&config.region)
            .with_access_key_id(&config.credentials.access_key_id)
            .with_secret_access_key(&config.credentials.secret_access_key)
            .with_virtual_hosted_style_request(config.virtual_hosted_style)
            .with_allow_http(config.allow_http);
        if let Some(endpoint) = &config.endpoint {
            builder = builder.with_endpoint(endpoint);
        }
        let s3 = builder.build().map_err(StorageError::Config)?;
        let inner: Arc<dyn ObjectStore> = match &config.key_prefix {
            Some(prefix) => {
                let prefix = Path::parse(prefix)
                    .map_err(|error| StorageError::Config(object_store::Error::from(error)))?;
                Arc::new(PrefixStore::new(s3, prefix))
            }
            None => Arc::new(s3),
        };
        Ok(Self { inner })
    }

    /// A store in memory, for tests: each one is empty and seen by this process only.
    pub fn in_memory() -> Self {
        Self { inner: Arc::new(InMemory::new()) }
    }
}

/// The back end's path for `key`.
fn location(key: &ContentKey) -> Result<Path, StorageError> {
    Path::parse(key.path()).map_err(|error| StorageError::Backend(object_store::Error::from(error)))
}

/// [`StorageError::NotFound`] for the back end's "not found", [`StorageError::Backend`] else.
fn read_error(error: object_store::Error) -> StorageError {
    match error {
        object_store::Error::NotFound { .. } => StorageError::NotFound,
        other => StorageError::Backend(other),
    }
}

impl ContentStore for ObjectContentStore {
    async fn put(&self, key: &ContentKey, content: Bytes) -> Result<(), StorageError> {
        let path = location(key)?;
        self.inner.put(&path, PutPayload::from(content)).await.map_err(StorageError::Backend)?;
        Ok(())
    }

    async fn get(&self, key: &ContentKey) -> Result<Bytes, StorageError> {
        let path = location(key)?;
        let found = self.inner.get(&path).await.map_err(read_error)?;
        found.bytes().await.map_err(read_error)
    }

    async fn delete(&self, key: &ContentKey) -> Result<(), StorageError> {
        let path = location(key)?;
        match self.inner.delete(&path).await {
            // The local back end says "not found" for a missing file, S3 says nothing: both are
            // what a delete wants.
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(other) => Err(StorageError::Backend(other)),
        }
    }

    async fn exists(&self, key: &ContentKey) -> Result<bool, StorageError> {
        let path = location(key)?;
        match self.inner.head(&path).await {
            Ok(_) => Ok(true),
            Err(object_store::Error::NotFound { .. }) => Ok(false),
            Err(other) => Err(StorageError::Backend(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::TenantId;

    use super::*;
    use crate::digest::Sha256Digest;

    fn key_of(tenant: i64, content: &[u8]) -> ContentKey {
        ContentKey::new(TenantId(tenant), Sha256Digest::of(content))
    }

    /// Put, exists, get, delete, exists again, and a second delete: what every back end must do.
    async fn round_trip(store: &ObjectContentStore) {
        let content = Bytes::from_static(b"%PDF-1.7 a drawing");
        let key = key_of(1, &content);
        assert!(!store.exists(&key).await.unwrap());
        store.put(&key, content.clone()).await.unwrap();
        assert!(store.exists(&key).await.unwrap());
        assert_eq!(store.get(&key).await.unwrap(), content);
        store.put(&key, content.clone()).await.unwrap();
        assert_eq!(store.get(&key).await.unwrap(), content);
        store.delete(&key).await.unwrap();
        assert!(!store.exists(&key).await.unwrap());
        assert!(matches!(store.get(&key).await, Err(StorageError::NotFound)));
        store.delete(&key).await.unwrap();
    }

    #[tokio::test]
    async fn the_local_back_end_stores_reads_and_deletes() {
        let folder = tempfile::tempdir().unwrap();
        let store = ObjectContentStore::local(folder.path()).unwrap();
        round_trip(&store).await;
    }

    #[tokio::test]
    async fn the_local_back_end_keeps_files_under_the_tenant_and_digest_and_no_staging_file() {
        let folder = tempfile::tempdir().unwrap();
        let store = ObjectContentStore::local(folder.path()).unwrap();
        let content = Bytes::from_static(b"some content");
        let key = key_of(3, &content);
        store.put(&key, content.clone()).await.unwrap();
        let file = folder.path().join(key.path());
        assert_eq!(std::fs::read(&file).unwrap(), content.to_vec());
        let siblings: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(siblings.len(), 1, "a staging file was left behind: {siblings:?}");
    }

    #[tokio::test]
    async fn the_local_back_end_creates_a_missing_folder() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("not").join("there");
        let store = ObjectContentStore::local(&root).unwrap();
        round_trip(&store).await;
    }

    /// The same calls the S3 back end goes through (`object_store`'s interface), against its
    /// in-memory store. This tests ERPCraft's side of the interface only: no S3 service is
    /// involved (`tests/s3_service.rs` does that, when one is configured).
    #[tokio::test]
    async fn the_object_store_interface_round_trips_in_memory() {
        round_trip(&ObjectContentStore::in_memory()).await;
    }

    #[tokio::test]
    async fn tenants_never_see_each_others_content() {
        let store = ObjectContentStore::in_memory();
        let content = Bytes::from_static(b"shared bytes");
        store.put(&key_of(1, &content), content.clone()).await.unwrap();
        assert!(!store.exists(&key_of(2, &content)).await.unwrap());
    }

    #[tokio::test]
    async fn an_s3_configuration_builds_without_contacting_the_service() {
        let credentials = crate::store::S3Credentials {
            access_key_id: "id".to_owned(),
            secret_access_key: "secret-example".to_owned(),
        };
        let mut config = S3Config::new("bucket", "us-east-1", credentials);
        config.endpoint = Some("https://s3.example.invalid".to_owned());
        config.key_prefix = Some("erpcraft/test".to_owned());
        let store = ObjectContentStore::s3(&config).unwrap();
        assert!(!format!("{store:?}").contains("secret-example"));
    }
}
