// SPDX-License-Identifier: AGPL-3.0-only
//! Where file content lives: [`ContentStore`], keyed by [`ContentKey`] (tenant and digest), and
//! its back ends.
//!
//! [`ObjectContentStore`] is the one implementation, over the `object_store` crate: a local or
//! mounted folder ([`ObjectContentStore::local`]), S3-compatible object storage
//! ([`ObjectContentStore::s3`]) and, for tests, memory ([`ObjectContentStore::in_memory`]).
//! Whatever back end a deployment uses must be reachable by every server (a shared or network
//! folder, or object storage), never a container's own disk, so a second server can take over
//! (the deployment rule of #93).

mod object;
mod s3;

use std::future::Future;

use bytes::Bytes;
use thiserror::Error;

use crate::digest::ContentKey;

pub use object::ObjectContentStore;
pub use s3::{S3Config, S3Credentials};

/// A failure of the content store. The messages say nothing of paths, buckets or keys; the
/// source, for the log, may name a path.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Nothing is stored under the key.
    #[error("no content is stored under that key")]
    NotFound,
    /// The back end refused or failed an operation.
    #[error("the file store failed")]
    Backend(#[source] object_store::Error),
    /// The back end could not be set up from its configuration.
    #[error("the file store is not configured correctly")]
    Config(#[source] object_store::Error),
    /// The local folder could not be created.
    #[error("the file store's folder cannot be created")]
    Folder(#[source] std::io::Error),
}

/// Content storage keyed by tenant and digest. Content under one key never changes (the key is
/// its digest), so writing a key twice writes the same bytes, and every operation may be
/// repeated safely.
pub trait ContentStore: Send + Sync {
    /// Stores `content` under `key`, all of it or nothing: a reader never sees part of it.
    fn put(
        &self,
        key: &ContentKey,
        content: Bytes,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The content under `key`, or [`StorageError::NotFound`].
    fn get(&self, key: &ContentKey) -> impl Future<Output = Result<Bytes, StorageError>> + Send;

    /// Removes the content under `key`; nothing there is not an error.
    fn delete(&self, key: &ContentKey) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Whether anything is stored under `key`.
    fn exists(&self, key: &ContentKey) -> impl Future<Output = Result<bool, StorageError>> + Send;
}
