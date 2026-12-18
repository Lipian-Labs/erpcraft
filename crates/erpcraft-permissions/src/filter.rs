// SPDX-License-Identifier: AGPL-3.0-only
// Ported from the Frappe framework (frappe/model/db_query.py),
// Copyright (c) 2015, Frappe Technologies Pvt. Ltd. and Contributors, MIT.
// Modified by the ERPCraft contributors: translated to Rust, 2026-12-10.
//! [`ListFilter`]: a [`RowFilter`] written as a parameterized SQL condition, Frappe's
//! `build_match_conditions` with bind values where Frappe escapes them into the text.
//!
//! The condition always starts with the tenant (`"tenant_id" = $n`), then one condition per
//! [`RowCondition`], joined with `AND`:
//!
//! - `"id" = ANY($n)` for the records the user is restricted to;
//! - `("column" IS NULL OR "column" = ANY($n))` for a link the user is restricted on;
//! - `FALSE` when no row may be listed.
//!
//! The columns come from the checked schema ([`erpcraft_meta::Schema::link_columns`]), the rest
//! is fixed text, and every value is a bind. Columns are unqualified, so the condition is for a
//! query whose `FROM` is the record type's table alone.

use erpcraft_auth::TenantId;
use erpcraft_core::permissions::{RowCondition, RowFilter};
use erpcraft_meta::{LinkColumn, SqlIdent};
use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;

use crate::error::PermissionError;

/// A value the condition binds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FilterBind {
    /// One id (the tenant's).
    Id(i64),
    /// A list of ids, bound as a `bigint[]`.
    Ids(Vec<i64>),
}

/// One piece of the condition, before its parameter number is known.
enum Piece<'c> {
    Tenant(i64),
    IdIn(Vec<i64>),
    LinkIn(&'c SqlIdent, Vec<i64>),
    Nothing,
}

/// Where a filter applies: the tenant, and the record type with its link columns.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FilterScope<'a> {
    /// The tenant whose rows are listed.
    pub(crate) tenant: TenantId,
    /// The record type listed.
    pub(crate) record_type: &'a str,
    /// Its link columns, from the checked schema.
    pub(crate) links: &'a [LinkColumn],
}

/// A `WHERE` condition limiting a list to the rows the user may read, and its bind values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListFilter {
    sql: String,
    binds: Vec<FilterBind>,
    whole_tenant: bool,
}

impl ListFilter {
    /// Writes `filter` for `scope`, numbering its parameters from `first_param` (1 when the
    /// query binds nothing before it).
    ///
    /// # Errors
    /// [`PermissionError::UnknownField`] if a condition names a field the record type lacks.
    pub(crate) fn write(
        filter: &RowFilter,
        scope: FilterScope<'_>,
        first_param: usize,
    ) -> Result<Self, PermissionError> {
        let whole_tenant = matches!(filter, RowFilter::Rows(conditions) if conditions.is_empty());
        let mut pieces = vec![Piece::Tenant(scope.tenant.0)];
        match filter {
            RowFilter::Nothing => pieces.push(Piece::Nothing),
            RowFilter::Rows(conditions) => {
                for condition in conditions {
                    pieces.push(piece(condition, scope)?);
                }
            }
        }
        let mut parts = Vec::new();
        let mut binds = Vec::new();
        let mut numbers = first_param..;
        for piece in pieces {
            let (part, bind) = render(piece, &mut numbers);
            parts.push(part);
            binds.extend(bind);
        }
        Ok(Self { sql: format!("({})", parts.join(" AND ")), binds, whole_tenant })
    }

    /// `true` when the condition limits the list to the tenant and nothing more: the user may
    /// read every record of the record type, with no user permission or owner rule narrowing
    /// it. The change feed sends a deleted record's event only then when the delete's audit row
    /// holds no link ids (one written before they were kept), since a record that is gone can't
    /// be checked against the user's permissions without them.
    pub fn is_whole_tenant(&self) -> bool {
        self.whole_tenant
    }

    /// The condition, to put after `WHERE` (or `AND`) in the query.
    pub fn sql(&self) -> &str {
        &self.sql
    }

    /// How many parameters the condition binds.
    pub fn param_count(&self) -> usize {
        self.binds.len()
    }

    /// Binds the condition's values onto `query`, after the values bound so far: bind the query's
    /// own parameters numbered before `first_param` first.
    pub fn bind_to<'q>(
        self,
        query: Query<'q, Postgres, PgArguments>,
    ) -> Query<'q, Postgres, PgArguments> {
        self.binds.into_iter().fold(query, |query, bind| match bind {
            FilterBind::Id(id) => query.bind(id),
            FilterBind::Ids(ids) => query.bind(ids),
        })
    }
}

fn piece<'c>(
    condition: &RowCondition,
    scope: FilterScope<'c>,
) -> Result<Piece<'c>, PermissionError> {
    match condition {
        RowCondition::IdIn(ids) => Ok(Piece::IdIn(ids.clone())),
        RowCondition::LinkIn { field, ids } => {
            let unknown = || PermissionError::UnknownField {
                record_type: scope.record_type.to_owned(),
                field: field.clone(),
            };
            let link = scope.links.iter().find(|link| &link.field == field).ok_or_else(unknown)?;
            Ok(Piece::LinkIn(&link.column, ids.clone()))
        }
    }
}

/// The text of one piece, taking parameter numbers from `numbers` (an endless range), and its
/// bind value.
fn render(
    piece: Piece<'_>,
    numbers: &mut impl Iterator<Item = usize>,
) -> (String, Option<FilterBind>) {
    let mut next = || numbers.next().unwrap_or_default();
    match piece {
        Piece::Tenant(tenant) => {
            (format!("\"tenant_id\" = ${}", next()), Some(FilterBind::Id(tenant)))
        }
        Piece::IdIn(ids) => (format!("\"id\" = ANY(${})", next()), Some(FilterBind::Ids(ids))),
        Piece::LinkIn(column, ids) => {
            let column = column.quoted();
            let text = format!("({column} IS NULL OR {column} = ANY(${}))", next());
            (text, Some(FilterBind::Ids(ids)))
        }
        Piece::Nothing => ("FALSE".to_owned(), None),
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_meta::Schema;

    use super::*;

    const TENANT: TenantId = TenantId(7);

    fn company_links() -> Vec<LinkColumn> {
        let schema = Schema::new(vec![
            erpcraft_core::currency(),
            erpcraft_core::country(),
            erpcraft_core::company(),
        ])
        .unwrap();
        schema.link_columns("company").unwrap()
    }

    fn write(filter: &RowFilter, first_param: usize) -> Result<ListFilter, PermissionError> {
        let links = company_links();
        let scope = FilterScope { tenant: TENANT, record_type: "company", links: &links };
        ListFilter::write(filter, scope, first_param)
    }

    #[test]
    fn no_conditions_still_name_the_tenant() {
        let filter = write(&RowFilter::Rows(vec![]), 1).unwrap();
        assert_eq!(filter.sql(), "(\"tenant_id\" = $1)");
        assert_eq!(filter.binds, [FilterBind::Id(7)]);
        assert!(filter.is_whole_tenant());
    }

    #[test]
    fn nothing_lists_no_row() {
        let filter = write(&RowFilter::Nothing, 1).unwrap();
        assert_eq!(filter.sql(), "(\"tenant_id\" = $1 AND FALSE)");
        assert_eq!(filter.param_count(), 1);
        assert!(!filter.is_whole_tenant());
    }

    #[test]
    fn a_restricted_list_is_not_the_whole_tenant() {
        let filter = RowFilter::Rows(vec![RowCondition::IdIn(vec![1])]);
        assert!(!write(&filter, 1).unwrap().is_whole_tenant());
    }

    #[test]
    fn conditions_bind_their_ids_numbered_from_the_first_parameter() {
        let filter = RowFilter::Rows(vec![
            RowCondition::IdIn(vec![1]),
            RowCondition::LinkIn { field: "parent_company".to_owned(), ids: vec![1, 3] },
        ]);
        let written = write(&filter, 3).unwrap();
        assert_eq!(
            written.sql(),
            "(\"tenant_id\" = $3 AND \"id\" = ANY($4) AND \
             (\"parent_company\" IS NULL OR \"parent_company\" = ANY($5)))"
        );
        assert_eq!(
            written.binds,
            [FilterBind::Id(7), FilterBind::Ids(vec![1]), FilterBind::Ids(vec![1, 3])]
        );
    }

    #[test]
    fn a_field_the_record_type_lacks_is_refused() {
        let filter = RowFilter::Rows(vec![RowCondition::LinkIn {
            field: "x\"; DROP TABLE company; --".to_owned(),
            ids: vec![1],
        }]);
        assert!(matches!(write(&filter, 1), Err(PermissionError::UnknownField { .. })));
    }
}
