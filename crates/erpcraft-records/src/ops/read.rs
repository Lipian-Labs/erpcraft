// SPDX-License-Identifier: AGPL-3.0-only
//! Read: a name turned into the id once, the permission asked about the stored record, then the
//! record and its rows. A single record type's record is decided on its link values.

use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{RecordKey, Subject};
use sqlx::PgConnection;

use super::support::stored;
use crate::error::RecordError;
use crate::policy::check_key;
use crate::scope::{Key, Scope, Stored};
use crate::shape::Shape;
use crate::store::{allow, load_record, load_single, record_id, single_facts};

/// Reads the record `key` names.
///
/// # Errors
/// As `Records::read`.
pub(crate) async fn read(
    schema: &Schema,
    conn: &mut PgConnection,
    (scope, key): (Scope<'_>, Key<'_>),
) -> Result<Stored, RecordError> {
    let shape = Shape::of(schema, scope.record_type)?;
    check_key(&shape, key)?;
    let tenant = scope.principal.tenant_id.0;
    if shape.is_single() {
        let facts = single_facts(conn, &shape, tenant).await?;
        allow(conn, schema, (scope, PermissionType::Read, Subject::New(&facts))).await?;
        let loaded = load_single(conn, &shape, tenant).await?;
        return stored(None, loaded);
    }
    let id = record_id(conn, &shape, (tenant, key)).await?;
    let subject = Subject::Stored(RecordKey::Id(id));
    allow(conn, schema, (scope, PermissionType::Read, subject)).await?;
    let loaded = load_record(conn, &shape, (tenant, id)).await?;
    stored(Some(id), loaded)
}
