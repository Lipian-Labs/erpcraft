// SPDX-License-Identifier: AGPL-3.0-only
//! [`Records`]: the generic operations over one checked schema, the API the server calls.

use std::sync::Arc;

use erpcraft_api::Record;
use erpcraft_auth::TenantId;
use erpcraft_meta::Schema;
use sqlx::PgConnection;

use crate::error::RecordError;
use crate::ops::{self, ChangeKind};
use crate::scope::{Key, Page, PageRequest, Scope, Stored, WriteTarget};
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

    /// Creates a record from `body`: every required field given, links by the target's name or
    /// by the id `_links` gives (`erpcraft_api::LINKS_KEY`). Returns it as stored (`id`, `name`,
    /// every field and `_links`) with its version. A record type named
    /// by a numbering series takes the series' next number in the caller's transaction, once
    /// nothing else can refuse the create before the insert; the body may not carry `name` then.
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

    /// Reads the record `key` names, with its version (read in the same statement as the
    /// record's row; its child rows by the statements after).
    ///
    /// Under `READ COMMITTED` each statement sees its own snapshot, so a change of child rows
    /// alone can commit between the row's read and the children's: the version returned is then
    /// older than the children returned. That costs a needless `PreconditionFailed` on a later
    /// write stating it, never a lost update. A caller that needs the two to match runs the read
    /// in a transaction at `REPEATABLE READ` or above, as the HTTP `GET` of one record does
    /// (`erpcraft-server`'s `records/read.rs`, through `db::begin_read_only`: `REPEATABLE READ,
    /// READ ONLY`).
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

    /// Replaces the record `target` names with `body`, which holds every required field (absent
    /// optional fields become empty, absent table fields lose their rows). Returns it as stored,
    /// with its new version. `target` is a [`Key`], or a [`WriteTarget`] (`key.expecting(..)`)
    /// to replace it only while it has the version the caller read.
    ///
    /// # Errors
    /// As [`Records::update`].
    pub async fn replace<'k, T: Into<WriteTarget<'k>>>(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        (target, body): (T, Record),
    ) -> Result<Stored, RecordError> {
        let change = (scope, target.into(), body, ChangeKind::Replace);
        ops::change(&self.schema, conn, change).await
    }

    /// Changes the fields of the record `target` names that `body` holds; a table field in it
    /// replaces all its rows. Returns the record as stored, with its new version (the same as
    /// before when nothing changed). `target` is a [`Key`], or a [`WriteTarget`] to change it
    /// only while it has the version the caller read.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`],
    /// [`RecordError::NotFound`], [`RecordError::Refused`], [`RecordError::PreconditionFailed`]
    /// (the record has another version than the one expected; checked after the permission
    /// and before the body), [`RecordError::Invalid`] (a fixed field changed too, and a link
    /// naming no record or one the user permissions refuse, alike), [`RecordError::Conflict`],
    /// [`RecordError::Database`], [`RecordError::Audit`].
    pub async fn update<'k, T: Into<WriteTarget<'k>>>(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        (target, body): (T, Record),
    ) -> Result<Stored, RecordError> {
        let change = (scope, target.into(), body, ChangeKind::Update);
        ops::change(&self.schema, conn, change).await
    }

    /// Deletes the record `target` names, with its child rows. `target` is a [`Key`], or a
    /// [`WriteTarget`] to delete it only while it has the version the caller read.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`],
    /// [`RecordError::NotFound`], [`RecordError::Refused`], [`RecordError::PreconditionFailed`]
    /// (another version than the one expected, or the record changed or went while the delete
    /// ran), [`RecordError::Conflict`] (other records still link to it),
    /// [`RecordError::Database`], [`RecordError::Audit`].
    pub async fn delete<'k, T: Into<WriteTarget<'k>>>(
        &self,
        conn: &mut PgConnection,
        scope: Scope<'_>,
        target: T,
    ) -> Result<(), RecordError> {
        ops::delete(&self.schema, conn, (scope, target.into())).await
    }

    /// One page of the records the caller may read that meet `page.filters`, in id order.
    ///
    /// # Errors
    /// [`RecordError::UnknownRecordType`], [`RecordError::NotAllowedHere`] (a single record
    /// type), [`RecordError::InvalidLimit`], [`RecordError::BadFilter`] (checked before anything
    /// is read), [`RecordError::BadCursor`],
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
    /// [`Records::read`] gives (its version included), with **no permission check**: only for a
    /// caller that has already authorized the operation itself (the server's user
    /// administration, which reads back the user it just created or disabled); never for a
    /// request's own read.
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
        let loaded = load_record(conn, &shape, (tenant.0, id)).await?;
        ops::stored(Some(id), loaded)
    }
}

/// Why [`Records::load_without_permission_check`] refuses a single record type.
const SINGLE_HAS_NO_ID: &str = "A single record type's record has no id to load it by.";
