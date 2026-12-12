// SPDX-License-Identifier: AGPL-3.0-only
//! The two calls the API server (#65) makes on every request: [`authorize`] for one record or a
//! record type, and [`list_filter`] for a list; and [`link_restrictions`], for a reader that shows
//! stored link values (a record's history) after [`authorize`] has let it read the record. Each loads what the decision reads in three
//! queries (the user's roles, their user permissions, the tenant's rules for the record type),
//! plus one for the record when one is named, and asks `erpcraft_core::permissions` for the
//! answer. Every query names the tenant (there is no row-level security yet, #91).
//!
//! There is no other way to an answer: the loaders are private, and the decision refuses what it
//! cannot see (an unknown user has no roles, a record type without rules grants nothing, a link
//! value not loaded refuses).

use erpcraft_auth::Principal;
use erpcraft_core::permissions::{Access, LinkRestriction, RecordFacts, Target};
use erpcraft_meta::{MetaError, PermissionType, RecordType, Schema};
use sqlx::PgConnection;

use crate::error::PermissionError;
use crate::filter::{FilterScope, ListFilter};
use crate::load::{RecordKey, load_actor, load_record, load_rules, load_user_permissions};

/// What a request wants to do.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// Who asks.
    pub principal: Principal,
    /// The record type, by name.
    pub record_type: &'a str,
    /// What they want to do.
    pub operation: PermissionType,
    /// What to: the record type, a stored record, or a record being created.
    pub subject: Subject<'a>,
}

/// What a request acts on.
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    /// The record type as a whole (list, report, export).
    RecordType,
    /// A stored record, by id or by name.
    Stored(RecordKey<'a>),
    /// A record being created, with the link values of the request's body (no id, no owner).
    New(&'a RecordFacts),
}

/// May `request.principal` do `request.operation` to `request.subject`?
///
/// # Errors
/// [`PermissionError::Refused`] with the reason, [`PermissionError::NotFound`] if a named record
/// is not in the tenant, [`PermissionError::Schema`] for a record type the schema lacks, or
/// [`PermissionError::Database`].
pub async fn authorize(
    conn: &mut PgConnection,
    schema: &Schema,
    request: &Request<'_>,
) -> Result<(), PermissionError> {
    let record_type = standalone(schema, request.record_type)?;
    let tenant = request.principal.tenant_id;
    let actor = load_actor(conn, request.principal).await?;
    let rules = load_rules(conn, tenant, request.record_type).await?;
    let access = Access { actor: &actor, record_type, rules: &rules };
    let stored;
    let target = match request.subject {
        Subject::RecordType => Target::RecordType,
        Subject::New(facts) => Target::Record(facts),
        Subject::Stored(key) => {
            stored = load_record(conn, schema, (tenant, request.record_type, key)).await?;
            Target::Record(&stored)
        }
    };
    access.decide(request.operation, target).map_err(PermissionError::Refused)
}

/// A list of `record_type` for `principal`, as a condition its query adds to `WHERE`, numbering
/// its parameters from `first_param`.
///
/// # Errors
/// [`PermissionError::Refused`] if the user may not list the record type at all,
/// [`PermissionError::Schema`] for a record type the schema lacks or a child record type, or
/// [`PermissionError::Database`].
pub async fn list_filter(
    conn: &mut PgConnection,
    schema: &Schema,
    (principal, record_type, first_param): (Principal, &str, usize),
) -> Result<ListFilter, PermissionError> {
    let definition = standalone(schema, record_type)?;
    let links = schema.link_columns(record_type)?;
    let actor = load_actor(conn, principal).await?;
    let rules = load_rules(conn, principal.tenant_id, record_type).await?;
    let access = Access { actor: &actor, record_type: definition, rules: &rules };
    let filter = access.list_filter()?;
    let scope = FilterScope { tenant: principal.tenant_id, record_type, links: &links };
    ListFilter::write(&filter, scope, first_param)
}

/// The link fields of `record_type` whose values `principal`'s user permissions restrict, each
/// with the ids it may hold: the rule [`authorize`] applies to a record's links
/// (`erpcraft_core::permissions::link_restrictions`), for one record type at once, in one query.
/// A caller showing link values a record held once (its history) hides those this refuses; it
/// asks [`authorize`] for the record first, since this says nothing about roles or rules.
///
/// # Errors
/// [`PermissionError::Schema`] for a record type the schema lacks or a child record type, or
/// [`PermissionError::Database`].
pub async fn link_restrictions(
    conn: &mut PgConnection,
    schema: &Schema,
    (principal, record_type): (Principal, &str),
) -> Result<Vec<LinkRestriction>, PermissionError> {
    let definition = standalone(schema, record_type)?;
    let permissions = load_user_permissions(conn, principal).await?;
    Ok(erpcraft_core::permissions::link_restrictions(&permissions, definition))
}

/// The standalone record type `name` of `schema`.
fn standalone<'s>(schema: &'s Schema, name: &str) -> Result<&'s RecordType, PermissionError> {
    // Refuses an unknown record type and a child one, whose rows are reached through the parent.
    schema.table_ident(name)?;
    schema
        .get(name)
        .ok_or_else(|| PermissionError::Schema(MetaError::UnknownRecordType(name.to_owned())))
}
