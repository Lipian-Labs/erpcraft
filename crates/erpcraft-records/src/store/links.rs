// SPDX-License-Identifier: AGPL-3.0-only
//! Names at the edge, ids inside: every link in a checked body, the record's own and its child
//! rows', carries the target's name and is stored as its id. Each name is looked up once per
//! request, within the caller's tenant; a name the tenant has no record of is noted, naming the
//! field (`table[index].field` in a row), and refused by `link_guard` together with the links
//! the caller's user permissions refuse, in the same words ([`missing_link`]), so a caller can't
//! tell a record they may not see from one that does not exist.
//!
//! A link the body names by id (`_links`, `body::links`) is looked up by that id instead, once
//! per request and within the tenant the same way: an id the tenant has no record of is noted
//! exactly as an unknown name is, and one it has goes on to the same permission check. Its
//! value in the checked body then takes the target's current name, so what the write compares
//! with the stored record, and the record it gives back, show the record linked to.

use std::collections::HashMap;

use erpcraft_api::ErrorDetail;
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::SqlIdent;
use sqlx::{AssertSqlSafe, PgConnection, Row};

use crate::body::{Checked, CheckedBody, detail};
use crate::error::RecordError;
use crate::shape::{ChildTable, Column, ColumnKind, Shape};
use crate::sql::{SqlValue, select_id_by_name, select_name_by_id};

/// A checked body ready to bind: links turned into ids.
#[derive(Debug, Clone)]
pub(crate) struct Resolved {
    /// One value per column of the shape.
    pub(crate) columns: Vec<SqlValue>,
    /// Per table field of the shape, its rows, one value per child column.
    pub(crate) children: Vec<Vec<Vec<SqlValue>>>,
    /// The record's own link fields and their target ids, for the permission check (a name not
    /// found is empty here).
    links: Vec<(String, Option<i64>)>,
    /// A detail for each link whose name the tenant has no record of, the record's own in the
    /// order of its columns, then its rows'; refused by `link_guard`, never written.
    pub(crate) missing: Vec<ErrorDetail>,
}

impl Resolved {
    /// `base` with the record's link values, as the permission decision reads a record.
    pub(crate) fn facts(&self, base: RecordFacts) -> RecordFacts {
        self.links.iter().fold(base, |facts, (field, id)| facts.link(field, *id))
    }

    /// The id the record's own link field `field` holds; `None` when it is empty or the record
    /// type has no such link.
    pub(crate) fn link_id(&self, field: &str) -> Option<i64> {
        self.links.iter().find(|(name, _)| name == field).and_then(|(_, id)| *id)
    }

    /// How many link fields the record itself has.
    pub(crate) fn link_count(&self) -> usize {
        self.links.len()
    }
}

/// The detail of a link at `path` to a record of `target` that the caller can't have: one the
/// tenant has no record of, or one their user permissions refuse, in the same words.
pub(crate) fn missing_link(path: &str, target: &SqlIdent) -> ErrorDetail {
    detail(path, &format!("names no `{}` record", target.as_str()))
}

/// Turns the links of `checked`, a body of `shape`, into ids within `tenant`. A name or id the
/// tenant has no record of is left empty and noted in [`Resolved::missing`], for the caller to
/// refuse through `link_guard` before anything is written. A link named by an id the tenant
/// has takes its target's current name in `checked`.
///
/// # Errors
/// [`RecordError::Database`].
pub(crate) async fn resolve(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, checked): (i64, &mut CheckedBody),
) -> Result<Resolved, RecordError> {
    let mut resolver = Resolver {
        conn,
        tenant,
        ids: HashMap::new(),
        names: HashMap::new(),
        details: Vec::new(),
    };
    let (columns, links) = resolver.columns(&shape.columns, &mut checked.columns).await?;
    let mut children = Vec::new();
    for (child, rows) in shape.children.iter().zip(&mut checked.children) {
        children.push(resolver.rows(child, rows).await?);
    }
    Ok(Resolved { columns, children, links, missing: resolver.details })
}

/// Looks names and ids up on one connection, each target and name or id once.
struct Resolver<'c> {
    conn: &'c mut PgConnection,
    tenant: i64,
    /// The id found for each target and name.
    ids: HashMap<(String, String), Option<i64>>,
    /// The name found for each target and id.
    names: HashMap<(String, i64), Option<String>>,
    details: Vec<ErrorDetail>,
}

/// The record's values ready to bind, and its link fields with their ids.
type ResolvedColumns = (Vec<SqlValue>, Vec<(String, Option<i64>)>);

impl Resolver<'_> {
    /// The record's own values, with its links' ids also listed by field.
    async fn columns(
        &mut self,
        columns: &[Column<'_>],
        values: &mut [Checked],
    ) -> Result<ResolvedColumns, RecordError> {
        let mut resolved = Vec::new();
        let mut links = Vec::new();
        for (column, value) in columns.iter().zip(values) {
            let bound = self.value(column, value, &column.field.name).await?;
            if let (ColumnKind::Link(_), SqlValue::Int(id)) = (&column.kind, &bound) {
                links.push((column.field.name.clone(), *id));
            }
            resolved.push(bound);
        }
        Ok((resolved, links))
    }

    /// The rows of table field `child`, ready to bind.
    async fn rows(
        &mut self,
        child: &ChildTable<'_>,
        rows: &mut [Vec<Checked>],
    ) -> Result<Vec<Vec<SqlValue>>, RecordError> {
        let mut resolved = Vec::new();
        for (index, row) in rows.iter_mut().enumerate() {
            let mut values = Vec::new();
            for (column, value) in child.columns.iter().zip(row.iter_mut()) {
                let path = format!("{}[{index}].{}", child.field.name, column.field.name);
                values.push(self.value(column, value, &path).await?);
            }
            resolved.push(values);
        }
        Ok(resolved)
    }

    /// The value to bind for `value` of `column`; a link's name or id is looked up, and one not
    /// found is noted against `path`. A link found by id takes its target's name.
    async fn value(
        &mut self,
        column: &Column<'_>,
        value: &mut Checked,
        path: &str,
    ) -> Result<SqlValue, RecordError> {
        let ColumnKind::Link(target) = &column.kind else {
            return Ok(SqlValue::of(value, None));
        };
        let id = match value {
            Checked::Link(None) => return Ok(SqlValue::Int(None)),
            Checked::Link(Some(name)) => self.lookup(target, name).await?,
            Checked::LinkById { id, name } => match self.name_of(target, *id).await? {
                Some(current) => {
                    *name = current;
                    Some(*id)
                }
                None => None,
            },
            _ => return Ok(SqlValue::of(value, None)),
        };
        if id.is_none() {
            self.details.push(missing_link(path, target));
        }
        Ok(SqlValue::Int(id))
    }

    /// The name of the record of `target` with id `id` in the tenant, if there is one.
    async fn name_of(&mut self, target: &SqlIdent, id: i64) -> Result<Option<String>, RecordError> {
        let key = (target.as_str().to_owned(), id);
        if let Some(found) = self.names.get(&key) {
            return Ok(found.clone());
        }
        let row = sqlx::query(AssertSqlSafe(select_name_by_id(target)))
            .bind(self.tenant)
            .bind(id)
            .fetch_optional(&mut *self.conn)
            .await?;
        let found = row.map(|row| row.try_get::<String, _>(0_usize)).transpose()?;
        self.names.insert(key, found.clone());
        Ok(found)
    }

    /// The id of the record of `target` named `name` in the tenant, if there is one.
    async fn lookup(&mut self, target: &SqlIdent, name: &str) -> Result<Option<i64>, RecordError> {
        let key = (target.as_str().to_owned(), name.to_owned());
        if let Some(found) = self.ids.get(&key) {
            return Ok(*found);
        }
        let row = sqlx::query(AssertSqlSafe(select_id_by_name(target)))
            .bind(self.tenant)
            .bind(name.to_owned())
            .fetch_optional(&mut *self.conn)
            .await?;
        let found = row.map(|row| row.try_get::<i64, _>(0_usize)).transpose()?;
        self.ids.insert(key, found);
        Ok(found)
    }
}
