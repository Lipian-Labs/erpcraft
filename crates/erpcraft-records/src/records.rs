// SPDX-License-Identifier: AGPL-3.0-only
//! [`Records`]: the generic operations over one checked schema, the API the server calls.

use std::sync::Arc;

use erpcraft_api::Record;
use erpcraft_auth::TenantId;
use erpcraft_meta::Schema;
use sqlx::PgConnection;

use crate::error::RecordError;
use crate::ops::{self, ChangeKind};
use crate::scope::{Key, Page, PageRequest, Scope, Stored};
use crate::shape::Shape;
use crate::store::load_record;

/// Create, read, replace, update, delete and list for every standalone and single record type
/// of a checked schema, from its definitions alone.
///
/// Every method runs on the caller's connection, inside the caller's transaction: none begins,
/// commits or rolls back, so a write, its audit row and whatever else the caller writes (the
/// server's idempotency row) commit or roll back together. After an error the caller rolls
/// back; [`RecordError::is_serialization_failure`] says when it may run the transaction again.
#[derive(Debug, Clone)]
pub struct Records {
    schema: Arc<Schema>,
}

impl Records {
    /// The operations over `schema`.
    pub fn new(schema: Arc<Schema>) -> Self {
        Self { schema }
    }

    /// The schema the operations are built from.
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// Creates a record from `body`: every required field given, links by the target's name.
    /// Returns it as stored (`id`, `name` and every field). A record type named by a numbering
    /// series takes the series' next number in the caller's transaction, once nothing else can
    /// refuse the create before the insert; the body may not carry `name` then.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`] (a single record type,
    /// a record type this crate cannot create), [`RecordError::Invalid`] (a series value missing
    /// among them, and a link naming no record or one the user permissions refuse, alike),
    /// [`RecordError::Refused`], [`RecordError::Conflict`] (a unique value taken, a
    /// series with no next number), [`RecordError::Database`], [`RecordError::Audit`].
    pub async fn create(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        body: Record,
    ) -> Result<Stored, RecordError> {
        ops::create(&self.schema, conn, (scope, body)).await
    }

    /// Reads the record `key` names.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`] (a key that does not
    /// fit the record type), [`RecordError::NotFound`], [`RecordError::Refused`],
    /// [`RecordError::Database`].
    pub async fn read(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        key: Key<'_>,
    ) -> Result<Stored, RecordError> {
        ops::read(&self.schema, conn, (scope, key)).await
    }

    /// Replaces the record `key` names with `body`, which holds every required field (absent
    /// optional fields become empty, absent table fields lose their rows). Returns it as stored.
    ///
    /// # Errors
    /// As [`Records::update`].
    pub async fn replace(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        (key, body): (Key<'_>, Record),
    ) -> Result<Stored, RecordError> {
        ops::change(&self.schema, conn, (scope, key, body, ChangeKind::Replace)).await
    }

    /// Changes the fields of the record `key` names that `body` holds; a table field in it
    /// replaces all its rows. Returns the record as stored.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`],
    /// [`RecordError::NotFound`], [`RecordError::Refused`], [`RecordError::Invalid`] (a fixed
    /// field changed too, and a link naming no record or one the user permissions refuse,
    /// alike), [`RecordError::Conflict`], [`RecordError::Database`], [`RecordError::Audit`].
    pub async fn update(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        (key, body): (Key<'_>, Record),
    ) -> Result<Stored, RecordError> {
        ops::change(&self.schema, conn, (scope, key, body, ChangeKind::Update)).await
    }

    /// Deletes the record `key` names, with its child rows.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`],
    /// [`RecordError::NotFound`], [`RecordError::Refused`], [`RecordError::Conflict`] (other
    /// records still link to it), [`RecordError::Database`], [`RecordError::Audit`].
    pub async fn delete(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        key: Key<'_>,
    ) -> Result<(), RecordError> {
        ops::delete(&self.schema, conn, (scope, key)).await
    }

    /// One page of the records the caller may read, in id order.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`] (a single record
    /// type), [`RecordError::InvalidLimit`], [`RecordError::BadCursor`],
    /// [`RecordError::Refused`], [`RecordError::Database`].
    pub async fn list(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        page: PageRequest<'_>,
    ) -> Result<Page, RecordError> {
        ops::list(&self.schema, conn, (scope, page)).await
    }

    /// The stored record `id` of standalone record type `record_type` in `tenant`, in the shape
    /// [`Records::read`] gives, with **no permission check**: only for a caller that has already
    /// authorized the operation itself (the server's user administration, which reads back the
    /// user it just created or disabled); never for a request's own read.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`] (a single record
    /// type, which has no id), [`RecordError::NotFound`], [`RecordError::Database`].
    pub async fn load_without_permission_check(
        &self,
        conn: &mut PgConnection,
        (record_type, tenant, id): (&str, TenantId, i64),
    ) -> Result<Stored, RecordError> {
        let shape = Shape::of(&self.schema, record_type)?;
        if shape.is_single() {
            return Err(RecordError::NotAllowedHere(SINGLE_HAS_NO_ID));
        }
        let record = load_record(conn, &shape, (tenant.0, id)).await?;
        Ok(Stored { id: Some(id), record })
    }
}

/// Why [`Records::load_without_permission_check`] refuses a single record type.
const SINGLE_HAS_NO_ID: &str = "A single record type's record has no id to load it by.";
