// SPDX-License-Identifier: AGPL-3.0-only
//! [`BoundClient`]: calls bound to the session the client held at one moment. A screen that
//! read records as one user must not write them as the next: once a sign-in, a sign-out or an
//! API key replaced the session (through any clone), every call of the bound client fails with
//! [`ClientError::SessionChanged`] and sends nothing. A refresh of that same session (a
//! rotation of its tokens, which keeps its lineage) does not end the binding: the bound client
//! signs with the rotated access token from then on.
//!
//! Each call checks the binding and reads the credentials to sign with under one lock of the
//! store, so no sign-in can come between the check and the signing. A call already sent when
//! the session is replaced is not recalled: its retries repeat the request as it was signed.

use erpcraft_api::{
    AttachmentInfo, ListQuery, Record, RecordTypeDescription, RecordTypeSummary, RecordVersion,
    RecoveryCodes, SessionResponse, TwoFactorCodeRequest, TwoFactorConfirmRequest, TwoFactorSetup,
    TwoFactorSetupRequest, TwoFactorStatus,
};

use crate::attachments::{FileContent, FileUpload};
use crate::client::Client;
use crate::error::ClientError;
use crate::key::IdempotencyKey;
use crate::path::RecordRef;
use crate::records::{Page, Written};
use crate::target::{Versioned, WriteTarget};
use crate::typed::{ApiRecord, TypedRecords};

/// A client whose record, attachment, meta, two-factor and refresh calls sign only with the
/// credentials of the session it was bound to ([`Client::bound`]). Cheap to clone; clones share
/// the binding.
#[derive(Debug, Clone)]
pub struct BoundClient {
    /// A clone of the client with the binding set: its `signed()` and `refresh()` check it.
    client: Client,
}

impl Client {
    /// Calls bound to the credentials the client holds now (a session or an API key): they
    /// fail with [`ClientError::SessionChanged`], sending nothing, once a sign-in, sign-out or
    /// API key has replaced them, and its refresh refreshes only that session.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`] without credentials.
    pub fn bound(&self) -> Result<BoundClient, ClientError> {
        let lineage = self.session_state().with(|store| {
            let signed_in = store.credentials().bearer().is_some();
            signed_in.then(|| store.stamp().lineage).ok_or(ClientError::NotSignedIn)
        })?;
        Ok(BoundClient { client: self.bound_to(lineage) })
    }
}

impl BoundClient {
    /// Whether the client still holds the session this one is bound to.
    pub fn is_current(&self) -> bool {
        self.client.session_state().with(|store| self.client.check_binding(store).is_ok())
    }

    /// A clone whose record and attachment writes send `key`, as
    /// [`Client::with_idempotency_key`]: the place to send a write again with the key a failed
    /// try gave back, since it is refused, sending nothing, once another session replaced this
    /// one (the server keeps keys per tenant and user, and would take it as new there).
    #[must_use]
    pub fn with_idempotency_key(&self, key: IdempotencyKey) -> Self {
        Self { client: self.client.with_idempotency_key(key) }
    }

    /// The record routes of `T`, typed and bound, as [`Client::records`].
    pub fn records<T: ApiRecord>(&self) -> TypedRecords<'_, T> {
        self.client.records()
    }

    /// As [`Client::list`].
    ///
    /// # Errors
    /// As [`Client::list`], and [`ClientError::SessionChanged`].
    pub async fn list(
        &self,
        record_type: &str,
        query: &ListQuery,
    ) -> Result<Page<Record>, ClientError> {
        self.client.list(record_type, query).await
    }

    /// As [`Client::create`].
    ///
    /// # Errors
    /// As [`Client::create`], and [`ClientError::SessionChanged`].
    pub async fn create(
        &self,
        record_type: &str,
        record: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.client.create(record_type, record).await
    }

    /// As [`Client::read`].
    ///
    /// # Errors
    /// As [`Client::read`], and [`ClientError::SessionChanged`].
    pub async fn read(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Record, ClientError> {
        self.client.read(record_type, record).await
    }

    /// As [`Client::read_versioned`].
    ///
    /// # Errors
    /// As [`Client::read`], and [`ClientError::SessionChanged`].
    pub async fn read_versioned(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Versioned<Record>, ClientError> {
        self.client.read_versioned(record_type, record).await
    }

    /// As [`Client::replace`].
    ///
    /// # Errors
    /// As [`Client::replace`], and [`ClientError::SessionChanged`].
    pub async fn replace(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.client.replace(record_type, target, body).await
    }

    /// As [`Client::update`].
    ///
    /// # Errors
    /// As [`Client::update`], and [`ClientError::SessionChanged`].
    pub async fn update(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.client.update(record_type, target, body).await
    }

    /// As [`Client::delete`].
    ///
    /// # Errors
    /// As [`Client::delete`], and [`ClientError::SessionChanged`].
    pub async fn delete(
        &self,
        record_type: &str,
        target: impl Into<WriteTarget<'_>>,
    ) -> Result<Written<()>, ClientError> {
        self.client.delete(record_type, target).await
    }

    /// As [`Client::read_single`].
    ///
    /// # Errors
    /// As [`Client::read_single`], and [`ClientError::SessionChanged`].
    pub async fn read_single(&self, record_type: &str) -> Result<Record, ClientError> {
        self.client.read_single(record_type).await
    }

    /// As [`Client::read_single_versioned`].
    ///
    /// # Errors
    /// As [`Client::read_single`], and [`ClientError::SessionChanged`].
    pub async fn read_single_versioned(
        &self,
        record_type: &str,
    ) -> Result<Versioned<Record>, ClientError> {
        self.client.read_single_versioned(record_type).await
    }

    /// As [`Client::replace_single`].
    ///
    /// # Errors
    /// As [`Client::replace_single`], and [`ClientError::SessionChanged`].
    pub async fn replace_single(
        &self,
        record_type: &str,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.client.replace_single(record_type, body).await
    }

    /// As [`Client::replace_single_expecting`].
    ///
    /// # Errors
    /// As [`Client::replace_single`], and [`ClientError::SessionChanged`].
    pub async fn replace_single_expecting(
        &self,
        record_type: &str,
        expected: Option<&RecordVersion>,
        body: &Record,
    ) -> Result<Written<Record>, ClientError> {
        self.client.replace_single_expecting(record_type, expected, body).await
    }

    /// As [`Client::list_attachments`].
    ///
    /// # Errors
    /// As [`Client::list_attachments`], and [`ClientError::SessionChanged`].
    pub async fn list_attachments(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
    ) -> Result<Vec<AttachmentInfo>, ClientError> {
        self.client.list_attachments(record_type, record).await
    }

    /// As [`Client::attach_file`].
    ///
    /// # Errors
    /// As [`Client::attach_file`], and [`ClientError::SessionChanged`].
    pub async fn attach_file(
        &self,
        record_type: &str,
        record: RecordRef<'_>,
        upload: FileUpload<'_>,
    ) -> Result<Written<AttachmentInfo>, ClientError> {
        self.client.attach_file(record_type, record, upload).await
    }

    /// As [`Client::read_file`].
    ///
    /// # Errors
    /// As [`Client::read_file`], and [`ClientError::SessionChanged`].
    pub async fn read_file(&self, file: i64) -> Result<AttachmentInfo, ClientError> {
        self.client.read_file(file).await
    }

    /// As [`Client::download_file`].
    ///
    /// # Errors
    /// As [`Client::download_file`], and [`ClientError::SessionChanged`].
    pub async fn download_file(
        &self,
        file: i64,
        max_bytes: usize,
    ) -> Result<FileContent, ClientError> {
        self.client.download_file(file, max_bytes).await
    }

    /// As [`Client::delete_file`].
    ///
    /// # Errors
    /// As [`Client::delete_file`], and [`ClientError::SessionChanged`].
    pub async fn delete_file(&self, file: i64) -> Result<Written<()>, ClientError> {
        self.client.delete_file(file).await
    }

    /// As [`Client::record_types`].
    ///
    /// # Errors
    /// As [`Client::record_types`], and [`ClientError::SessionChanged`].
    pub async fn record_types(&self) -> Result<Vec<RecordTypeSummary>, ClientError> {
        self.client.record_types().await
    }

    /// As [`Client::record_type`].
    ///
    /// # Errors
    /// As [`Client::record_type`], and [`ClientError::SessionChanged`].
    pub async fn record_type(&self, name: &str) -> Result<RecordTypeDescription, ClientError> {
        self.client.record_type(name).await
    }

    /// As [`Client::two_factor_status`].
    ///
    /// # Errors
    /// As [`Client::two_factor_status`], and [`ClientError::SessionChanged`].
    pub async fn two_factor_status(&self) -> Result<TwoFactorStatus, ClientError> {
        self.client.two_factor_status().await
    }

    /// As [`Client::set_up_two_factor`].
    ///
    /// # Errors
    /// As [`Client::set_up_two_factor`], and [`ClientError::SessionChanged`].
    pub async fn set_up_two_factor(
        &self,
        request: TwoFactorSetupRequest,
    ) -> Result<TwoFactorSetup, ClientError> {
        self.client.set_up_two_factor(request).await
    }

    /// As [`Client::confirm_two_factor`]: the binding holds afterwards, since confirming ends
    /// the person's other sessions but not this one.
    ///
    /// # Errors
    /// As [`Client::confirm_two_factor`], and [`ClientError::SessionChanged`].
    pub async fn confirm_two_factor(
        &self,
        request: TwoFactorConfirmRequest,
    ) -> Result<RecoveryCodes, ClientError> {
        self.client.confirm_two_factor(request).await
    }

    /// As [`Client::replace_recovery_codes`].
    ///
    /// # Errors
    /// As [`Client::replace_recovery_codes`], and [`ClientError::SessionChanged`].
    pub async fn replace_recovery_codes(
        &self,
        request: TwoFactorCodeRequest,
    ) -> Result<RecoveryCodes, ClientError> {
        self.client.replace_recovery_codes(request).await
    }

    /// As [`Client::disable_two_factor`].
    ///
    /// # Errors
    /// As [`Client::disable_two_factor`], and [`ClientError::SessionChanged`].
    pub async fn disable_two_factor(
        &self,
        request: TwoFactorCodeRequest,
    ) -> Result<(), ClientError> {
        self.client.disable_two_factor(request).await
    }

    /// Refreshes the bound session, as [`Client::refresh`], and only it: the ticket is taken
    /// only while the store holds the bound lineage (one lock), so a successor's refresh token
    /// is never presented nor marked spent.
    ///
    /// # Errors
    /// As [`Client::refresh`]; [`ClientError::SessionChanged`] (in place of
    /// [`ClientError::CredentialsChanged`]) when a sign-in, sign-out or API key replaced the
    /// session before or during the refresh; [`ClientError::NotSignedIn`] when the bound
    /// credentials are an API key, which has no session to refresh.
    pub async fn refresh(&self) -> Result<SessionResponse, ClientError> {
        self.client.refresh().await
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "bound_tests.rs"]
mod bound_tests;
