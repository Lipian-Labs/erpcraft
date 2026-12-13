// SPDX-License-Identifier: AGPL-3.0-only
//! [`FilesConfig`]: where attachments' content is stored (a folder every server reaches, or an
//! S3-compatible bucket), and the largest upload; and the environment variables that set it.
//!
//! With no store set, the server starts and the attachment routes answer `503
//! ATTACHMENTS_NOT_CONFIGURED`. Removing content no row names any more (the sweep) is off unless
//! `ERPCRAFT_FILES_SWEEP=on` (see [`FilesConfig::sweep`]). The S3 keys are secrets: `Debug`
//! never shows them and no error repeats a value read.

use std::fmt;
use std::path::PathBuf;

use erpcraft_files::checks::DEFAULT_MAX_FILE_SIZE;

use super::env::SettingsError;

/// A folder every server reaches (a network share or a mounted volume).
const FILES_DIR: &str = "ERPCRAFT_FILES_DIR";
/// The S3 service's URL, for anything but AWS.
const S3_ENDPOINT: &str = "ERPCRAFT_S3_ENDPOINT";
/// The bucket; setting it chooses S3.
const S3_BUCKET: &str = "ERPCRAFT_S3_BUCKET";
/// The region.
const S3_REGION: &str = "ERPCRAFT_S3_REGION";
/// The access key id.
const S3_ACCESS_KEY_ID: &str = "ERPCRAFT_S3_ACCESS_KEY_ID";
/// The secret access key.
const S3_SECRET_ACCESS_KEY: &str = "ERPCRAFT_S3_SECRET_ACCESS_KEY";
/// A path every key starts with.
const S3_PREFIX: &str = "ERPCRAFT_S3_PREFIX";
/// `true` (the default) for path-style addressing, `false` for virtual-hosted.
const S3_PATH_STYLE: &str = "ERPCRAFT_S3_PATH_STYLE";
/// `on` to remove content no attachment row names any more, `off` (the default) to keep it.
const FILES_SWEEP: &str = "ERPCRAFT_FILES_SWEEP";

/// The S3 variables other than the bucket: any of them set without a bucket is a mistake.
const S3_OTHERS: [&str; 6] =
    [S3_ENDPOINT, S3_REGION, S3_ACCESS_KEY_ID, S3_SECRET_ACCESS_KEY, S3_PREFIX, S3_PATH_STYLE];

/// The region when none is set, the one most S3 services that are not AWS answer to.
pub const DEFAULT_S3_REGION: &str = "us-east-1";

/// Where attachments' content lives and how large an upload may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesConfig {
    /// The content store; `None` leaves attachments off (their routes answer 503).
    pub store: Option<ContentStoreConfig>,
    /// The largest upload, in bytes: a larger request body is refused (`413`) before it is read
    /// in full. 25 MiB by default (erpcraft-files' `DEFAULT_MAX_FILE_SIZE`).
    pub max_upload_size: u64,
    /// Whether content no attachment row names any more is removed from the store (the sweep,
    /// after deletes and on the clean-up job's schedule); `false` by default
    /// (`ERPCRAFT_FILES_SWEEP=on` sets it). Off, deleting an attachment or its record still
    /// deletes the rows and queues their content, which then only takes space; switched on
    /// later, the sweep removes what was queued. On, one case can lose content until the store
    /// fences its deletes: a store delete lands after its lock is gone (the sweep's database
    /// session ended while the store was removing the content, or the store reported an error
    /// or a time-out and applied the delete later), and before it lands an upload of identical
    /// content (the same tenant, the same bytes) finds the object, skips storing it, and commits;
    /// the removal then lands and the new attachment has no content.
    pub sweep: bool,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self { store: None, max_upload_size: DEFAULT_MAX_FILE_SIZE, sweep: false }
    }
}

/// A content store every server reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentStoreConfig {
    /// A local or mounted folder (`ERPCRAFT_FILES_DIR`), created if missing.
    Folder(PathBuf),
    /// An S3-compatible bucket (`ERPCRAFT_S3_*`).
    S3(S3StoreConfig),
}

/// An S3-compatible bucket. `Debug` shows neither key.
#[derive(Clone, PartialEq, Eq)]
pub struct S3StoreConfig {
    /// The service's URL; `None` for AWS.
    pub endpoint: Option<String>,
    /// The bucket.
    pub bucket: String,
    /// The region ([`DEFAULT_S3_REGION`] when unset).
    pub region: String,
    /// The access key id. Secret.
    pub access_key_id: String,
    /// The secret access key. Secret.
    pub secret_access_key: String,
    /// A path every key starts with, so one bucket can serve several deployments.
    pub prefix: Option<String>,
    /// Path-style addressing (`host/bucket/key`), which most self-hosted services need; `false`
    /// for virtual-hosted (`bucket.host/key`).
    pub path_style: bool,
}

impl fmt::Debug for S3StoreConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("S3StoreConfig")
            .field("endpoint", &self.endpoint)
            .field("bucket", &self.bucket)
            .field("region", &self.region)
            .field("access_key_id", &"<redacted>")
            .field("secret_access_key", &"<redacted>")
            .field("prefix", &self.prefix)
            .field("path_style", &self.path_style)
            .finish()
    }
}

impl FilesConfig {
    /// Sets the store from the environment (`ERPCRAFT_FILES_DIR`, or `ERPCRAFT_S3_*`, read
    /// through `lookup`, which gives a variable's value by name); with neither, the store stays as
    /// it is. Sets [`FilesConfig::sweep`] from `ERPCRAFT_FILES_SWEEP` (`on` or `off`) when set.
    ///
    /// # Errors
    /// [`SettingsError::Invalid`] for a blank value, a path-style flag that is not `true` or
    /// `false`, a sweep setting that is not `on` or `off`, or a folder and a bucket both set
    /// (named as `ERPCRAFT_FILES_DIR`);
    /// [`SettingsError::Missing`] for a bucket without its key pair, or another S3 variable
    /// without a bucket. Values are never repeated.
    pub fn read_env(
        &mut self,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<(), SettingsError> {
        if let Some(sweep) = sweep_setting(&lookup)? {
            self.sweep = sweep;
        }
        let folder = present(&lookup, FILES_DIR)?;
        // Two stores are one mistake, said before anything the S3 settings lack.
        if folder.is_some() && lookup(S3_BUCKET).is_some() {
            return Err(SettingsError::Invalid(FILES_DIR));
        }
        let s3 = read_s3(&lookup)?;
        match (folder, s3) {
            (Some(_), Some(_)) => Err(SettingsError::Invalid(FILES_DIR)),
            (Some(folder), None) => {
                self.store = Some(ContentStoreConfig::Folder(PathBuf::from(folder)));
                Ok(())
            }
            (None, Some(s3)) => {
                self.store = Some(ContentStoreConfig::S3(s3));
                Ok(())
            }
            (None, None) => Ok(()),
        }
    }
}

/// The S3 settings, if a bucket is set.
fn read_s3(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<S3StoreConfig>, SettingsError> {
    let Some(bucket) = present(lookup, S3_BUCKET)? else {
        let stray = S3_OTHERS.iter().any(|name| lookup(name).is_some());
        return if stray { Err(SettingsError::Missing(S3_BUCKET)) } else { Ok(None) };
    };
    let access_key_id =
        present(lookup, S3_ACCESS_KEY_ID)?.ok_or(SettingsError::Missing(S3_ACCESS_KEY_ID))?;
    let secret_access_key = present(lookup, S3_SECRET_ACCESS_KEY)?
        .ok_or(SettingsError::Missing(S3_SECRET_ACCESS_KEY))?;
    Ok(Some(S3StoreConfig {
        endpoint: present(lookup, S3_ENDPOINT)?,
        bucket,
        region: present(lookup, S3_REGION)?.unwrap_or_else(|| DEFAULT_S3_REGION.to_owned()),
        access_key_id,
        secret_access_key,
        prefix: present(lookup, S3_PREFIX)?,
        path_style: path_style(lookup)?,
    }))
}

/// The variable `name`, trimmed, if it is set; a blank value is refused.
fn present(
    lookup: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<Option<String>, SettingsError> {
    match lookup(name) {
        Some(text) if text.trim().is_empty() => Err(SettingsError::Invalid(name)),
        Some(text) => Ok(Some(text.trim().to_owned())),
        None => Ok(None),
    }
}

/// `ERPCRAFT_FILES_SWEEP`: `on` or `off`, `None` when unset.
fn sweep_setting(lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<bool>, SettingsError> {
    match present(lookup, FILES_SWEEP)?.as_deref() {
        None => Ok(None),
        Some("on") => Ok(Some(true)),
        Some("off") => Ok(Some(false)),
        Some(_) => Err(SettingsError::Invalid(FILES_SWEEP)),
    }
}

/// `ERPCRAFT_S3_PATH_STYLE`: `true` when unset.
fn path_style(lookup: &impl Fn(&str) -> Option<String>) -> Result<bool, SettingsError> {
    match present(lookup, S3_PATH_STYLE)?.as_deref() {
        None | Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        Some(_) => Err(SettingsError::Invalid(S3_PATH_STYLE)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const SECRET: &str = "very-secret-example-value";
    const KEY_ID: &str = "AKIDEXAMPLEKEYID";

    fn read(pairs: &[(&str, &str)]) -> Result<FilesConfig, SettingsError> {
        let map: HashMap<String, String> =
            pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        let mut config = FilesConfig::default();
        config.read_env(|name: &str| map.get(name).cloned())?;
        Ok(config)
    }

    fn s3_pairs() -> Vec<(&'static str, &'static str)> {
        vec![(S3_BUCKET, "erp"), (S3_ACCESS_KEY_ID, KEY_ID), (S3_SECRET_ACCESS_KEY, SECRET)]
    }

    #[test]
    fn no_variables_leave_attachments_off_with_the_default_limit() {
        let config = read(&[]).unwrap();
        assert_eq!(config, FilesConfig::default());
        assert_eq!(config.store, None);
        assert_eq!(config.max_upload_size, 26_214_400);
    }

    #[test]
    fn a_folder_is_read() {
        let config = read(&[(FILES_DIR, "/srv/erpcraft/files")]).unwrap();
        let expected = ContentStoreConfig::Folder(PathBuf::from("/srv/erpcraft/files"));
        assert_eq!(config.store, Some(expected));
    }

    #[test]
    fn a_bucket_with_its_keys_is_read_with_the_defaults() {
        let config = read(&s3_pairs()).unwrap();
        let Some(ContentStoreConfig::S3(s3)) = config.store else { panic!("no S3 store") };
        assert_eq!((s3.bucket.as_str(), s3.region.as_str()), ("erp", "us-east-1"));
        assert_eq!((s3.endpoint, s3.prefix, s3.path_style), (None, None, true));
    }

    #[test]
    fn every_s3_variable_is_read() {
        let mut pairs = s3_pairs();
        pairs.extend([
            (S3_ENDPOINT, "https://nas.example:9000"),
            (S3_REGION, "eu-west-1"),
            (S3_PREFIX, "erpcraft/production"),
            (S3_PATH_STYLE, "false"),
        ]);
        let config = read(&pairs).unwrap();
        let Some(ContentStoreConfig::S3(s3)) = config.store else { panic!("no S3 store") };
        assert_eq!(s3.endpoint.as_deref(), Some("https://nas.example:9000"));
        assert_eq!(s3.region, "eu-west-1");
        assert_eq!(s3.prefix.as_deref(), Some("erpcraft/production"));
        assert!(!s3.path_style);
    }

    #[test]
    fn mistakes_are_named_by_their_variable() {
        let both = [(FILES_DIR, "/srv/files"), (S3_BUCKET, "erp")];
        assert_eq!(read(&both).unwrap_err(), SettingsError::Invalid(FILES_DIR));
        let no_secret = [(S3_BUCKET, "erp"), (S3_ACCESS_KEY_ID, KEY_ID)];
        assert_eq!(read(&no_secret).unwrap_err(), SettingsError::Missing(S3_SECRET_ACCESS_KEY));
        let no_bucket = [(S3_REGION, "eu-west-1")];
        assert_eq!(read(&no_bucket).unwrap_err(), SettingsError::Missing(S3_BUCKET));
        assert_eq!(read(&[(FILES_DIR, "  ")]).unwrap_err(), SettingsError::Invalid(FILES_DIR));
        let mut style = s3_pairs();
        style.push((S3_PATH_STYLE, "maybe"));
        assert_eq!(read(&style).unwrap_err(), SettingsError::Invalid(S3_PATH_STYLE));
    }

    #[test]
    fn the_sweep_is_off_unless_switched_on_and_only_on_or_off_is_taken() {
        assert!(!read(&[]).unwrap().sweep, "off by default");
        assert!(read(&[(FILES_SWEEP, "on")]).unwrap().sweep);
        assert!(!read(&[(FILES_SWEEP, "off")]).unwrap().sweep);
        for wrong in ["true", "ON", "yes", " "] {
            let refused = read(&[(FILES_SWEEP, wrong)]).unwrap_err();
            assert_eq!(refused, SettingsError::Invalid(FILES_SWEEP), "{wrong:?}");
        }
    }

    #[test]
    fn debug_and_errors_never_show_the_keys() {
        let config = read(&s3_pairs()).unwrap();
        let shown = format!("{config:?}");
        assert!(!shown.contains(SECRET) && !shown.contains(KEY_ID), "{shown}");
        let error = read(&[(S3_BUCKET, "erp"), (S3_ACCESS_KEY_ID, KEY_ID)]).unwrap_err();
        assert!(!format!("{error} {error:?}").contains(KEY_ID));
    }
}
