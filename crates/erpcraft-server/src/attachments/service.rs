// SPDX-License-Identifier: AGPL-3.0-only
//! The attachment service the server holds: erpcraft-files' [`AttachmentService`] over the content
//! store the configuration names (a folder every server reaches, or an S3-compatible bucket), with
//! the configured upload limit; and that limit as the upload routes' body limit.

use erpcraft_files::checks::UploadLimits;
use erpcraft_files::{AttachmentService, ObjectContentStore, S3Config, S3Credentials};
use erpcraft_meta::Schema;

use crate::app::StartError;
use crate::config::{Config, ContentStoreConfig, FilesConfig, S3StoreConfig};

/// The attachment service over the server's content store.
pub(crate) type Attachments = AttachmentService<ObjectContentStore>;

/// The content store `config` names, opened (a missing folder is created, which blocks: call it
/// at start-up); `None` when it names none.
///
/// # Errors
/// [`StartError::Files`] if the folder can't be created or the S3 settings are refused.
pub(crate) fn open_content_store(
    config: &FilesConfig,
) -> Result<Option<ObjectContentStore>, StartError> {
    let opened = match &config.store {
        None => return Ok(None),
        Some(ContentStoreConfig::Folder(folder)) => ObjectContentStore::local(folder),
        Some(ContentStoreConfig::S3(s3)) => ObjectContentStore::s3(&s3_config(s3)),
    };
    opened.map(Some).map_err(StartError::Files)
}

/// The attachment service over `store`, deciding permissions with `schema` and refusing uploads
/// over `config.files.max_upload_size`; every kind of file erpcraft-files knows is allowed.
pub(crate) fn attachment_service(
    store: ObjectContentStore,
    schema: &Schema,
    config: &Config,
) -> Attachments {
    let limits = UploadLimits { max_size: config.files.max_upload_size, ..UploadLimits::default() };
    AttachmentService::new(store, schema.clone(), limits)
}

/// The upload routes' body limit: the largest upload, as Axum counts it.
pub(crate) fn upload_body_limit(config: &FilesConfig) -> usize {
    usize::try_from(config.max_upload_size).unwrap_or(usize::MAX)
}

/// erpcraft-files' S3 configuration for `s3`: verified HTTPS only (no plain HTTP, no unverified
/// certificate), path-style unless asked otherwise.
fn s3_config(s3: &S3StoreConfig) -> S3Config {
    let credentials = S3Credentials {
        access_key_id: s3.access_key_id.clone(),
        secret_access_key: s3.secret_access_key.clone(),
    };
    let mut config = S3Config::new(&s3.bucket, &s3.region, credentials);
    config.endpoint = s3.endpoint.clone();
    config.key_prefix = s3.prefix.clone();
    config.virtual_hosted_style = !s3.path_style;
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3() -> S3StoreConfig {
        S3StoreConfig {
            endpoint: Some("https://s3.example.invalid".to_owned()),
            bucket: "erp".to_owned(),
            region: "eu-west-1".to_owned(),
            access_key_id: "id".to_owned(),
            secret_access_key: "secret-example".to_owned(),
            prefix: Some("erpcraft/test".to_owned()),
            path_style: true,
        }
    }

    #[test]
    fn no_store_configured_opens_none() {
        assert!(open_content_store(&FilesConfig::default()).unwrap().is_none());
    }

    #[tokio::test]
    async fn an_s3_store_is_built_from_the_settings_without_contacting_the_service() {
        let config = s3_config(&s3());
        assert_eq!((config.bucket.as_str(), config.region.as_str()), ("erp", "eu-west-1"));
        assert_eq!(config.endpoint.as_deref(), Some("https://s3.example.invalid"));
        assert_eq!(config.key_prefix.as_deref(), Some("erpcraft/test"));
        assert!(!config.virtual_hosted_style && !config.allow_http);
        assert!(!config.allow_invalid_certificates);
        let store = Some(ContentStoreConfig::S3(s3()));
        let files = FilesConfig { store, ..FilesConfig::default() };
        assert!(open_content_store(&files).unwrap().is_some());
    }

    #[test]
    fn the_upload_limit_is_the_body_limit() {
        let files = FilesConfig { max_upload_size: 1024, ..FilesConfig::default() };
        assert_eq!(upload_body_limit(&files), 1024);
    }
}
