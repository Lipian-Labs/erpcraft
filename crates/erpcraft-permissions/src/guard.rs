// SPDX-License-Identifier: AGPL-3.0-only
//! The two calls the API server (#65) makes on every request: [`authorize`] for one record or a
//! record type, and [`list_filter`] for a list; and [`link_restrictions`], for a reader that shows
//! stored link values (a record's history) after [`authorize`] has let it read the record. Each loads what the decision reads in three
//! queries (the user's roles, their user permissions, the tenant's rules for the record type),
//! plus one for the record when one is named, and asks `erpcraft_core::permissions` for the
//! answer. Every query names the tenant, and the caller's transaction has set it, as row-level
//! security requires (#21).
//!
//! There is no other way to an answer: the loaders are private, and the decision refuses what it
//! cannot see (an unknown user has no roles, a record type without rules grants nothing, a link
//! value not loaded refuses).

use std::collections::BTreeMap;

use erpcraft_auth::{Principal, TenantId};
use erpcraft_core::permissions::{
    Access, Actor, LinkRestriction, RecordFacts, Target, TypeRights, row_link_allowed,
};
use erpcraft_meta::{MetaError, PermissionRule, PermissionType, RecordType, Schema};
use sqlx::PgConnection;

use crate::error::PermissionError;
use crate::filter::{FilterScope, ListFilter};
use crate::load::{
    RecordKey, load_actor, load_all_rules, load_record, load_records, load_rules,
    load_user_permissions,
};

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
    let policy = load_policy(conn, schema, (request.principal, request.record_type)).await?;
    let access = policy.access();
    let tenant = request.principal.tenant_id;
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

/// What every decision about one record type for one user reads, loaded once by
/// [`load_policy`]: the record type, the user's roles and user permissions, and the tenant's
/// rules for the record type. [`Policy::decide`] then answers for any record's facts in memory,
/// and [`Policy::allows_row_link`] for a link in one of its child rows, so a caller that must
/// ask several times (`erpcraft-records` emptying each refused link in turn, then asking about
/// each row's link) makes the same queries however many times it asks.
#[derive(Debug, Clone)]
pub struct Policy<'s> {
    record_type: &'s RecordType,
    actor: Actor,
    rules: Vec<PermissionRule>,
}

impl Policy<'_> {
    /// May the user do `operation` to the record `facts` describes (a stored record's id and
    /// links, or a new record's links)? The same answer [`authorize`] gives with these facts.
    ///
    /// # Errors
    /// [`PermissionError::Refused`] with the reason.
    pub fn decide(
        &self,
        operation: PermissionType,
        facts: &RecordFacts,
    ) -> Result<(), PermissionError> {
        self.access().decide(operation, Target::Record(facts)).map_err(PermissionError::Refused)
    }

    /// May a child row of a record of this record type link to the record `id` of record type
    /// `target`, by the user's user permissions (`erpcraft_core::permissions::row_link_allowed`)?
    /// Decided in memory, as [`Policy::decide`] is, which reads the record's own links only: a
    /// write asks this for each link its rows hold.
    pub fn allows_row_link(&self, target: &str, id: i64) -> bool {
        row_link_allowed(&self.actor.user_permissions, self.record_type, (target, id))
    }

    /// What the user's roles grant on the record type as a whole (`Access::type_rights`): what
    /// a UI shows, not a decision; every right in it is still decided record by record.
    pub fn rights(&self) -> TypeRights {
        self.access().type_rights()
    }

    fn access(&self) -> Access<'_> {
        Access { actor: &self.actor, record_type: self.record_type, rules: &self.rules }
    }
}

/// What `principal`'s roles grant on every standalone and single record type of `schema`
/// ([`Policy::rights`] for each), in schema order, child record types left out (their rows are
/// reached through the parent). A record type the user has no right on comes with empty
/// rights. Three queries however many record types there are: the user's roles, their user
/// permissions, and the tenant's rules for every record type.
///
/// # Errors
/// [`PermissionError::Database`].
pub async fn record_type_rights<'s>(
    conn: &mut PgConnection,
    schema: &'s Schema,
    principal: Principal,
) -> Result<Vec<(&'s RecordType, TypeRights)>, PermissionError> {
    let actor = load_actor(conn, principal).await?;
    let all_rules = load_all_rules(conn, principal.tenant_id).await?;
    let rights = schema
        .record_types()
        .iter()
        .filter(|record_type| !record_type.is_child())
        .map(|record_type| {
            let rules = all_rules.get(&record_type.name).map_or(&[][..], Vec::as_slice);
            (record_type, Access { actor: &actor, record_type, rules }.type_rights())
        })
        .collect();
    Ok(rights)
}

/// The [`Policy`] of `principal` on `record_type`, in the three queries [`authorize`] makes
/// before it looks at a record (the user's roles, their user permissions, the tenant's rules).
///
/// # Errors
/// [`PermissionError::Schema`] for a record type the schema lacks or a child record type, or
/// [`PermissionError::Database`].
pub async fn load_policy<'s>(
    conn: &mut PgConnection,
    schema: &'s Schema,
    (principal, record_type): (Principal, &str),
) -> Result<Policy<'s>, PermissionError> {
    let definition = standalone(schema, record_type)?;
    let actor = load_actor(conn, principal).await?;
    let rules = load_rules(conn, principal.tenant_id, record_type).await?;
    Ok(Policy { record_type: definition, actor, rules })
}

/// The facts of the stored records `ids` of `record_type` in `tenant`, by id, in one query, for
/// [`Policy::decide`]: with a [`Policy`] of the same record type, the answer for each is the one
/// [`authorize`] gives for that record by id. An id the tenant has no record for is left out, as
/// [`authorize`] answers it [`PermissionError::NotFound`]. For a reader that decides many records
/// at once (a user's activity across records) with the same queries however many there are.
///
/// # Errors
/// [`PermissionError::Schema`] for a record type the schema lacks or a child record type, or
/// [`PermissionError::Database`].
pub async fn load_stored_facts(
    conn: &mut PgConnection,
    schema: &Schema,
    (tenant, record_type, ids): (TenantId, &str, &[i64]),
) -> Result<BTreeMap<i64, RecordFacts>, PermissionError> {
    standalone(schema, record_type)?;
    load_records(conn, schema, (tenant, record_type, ids)).await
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
