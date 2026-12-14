// SPDX-License-Identifier: AGPL-3.0-only
//! Names at the edge, ids inside: every link in a checked body, the record's own and its child
//! rows', carries the target's name and is stored as its id. Each name is looked up once per
//! request, within the caller's tenant; a name the tenant has no record of is noted, naming the
//! field (`table[index].field` in a row), and refused by `link_guard` together with the links
//! the caller's user permissions refuse, in the same words ([`missing_link`]), so a caller can't
//! tell a record they may not see from one that does not exist. The user permissions are asked
//! about the rows' links as about the record's own: every link a row names is listed with its
//! path and the id found ([`RowLink`]) for `link_guard` to decide on.
//!
//! A link the body names by id (`_links`, `body::links`) is linked by that id only where the id
//! tells the caller nothing new: the stored record already holds that link in that place, or
//! the id's record is currently called what the field says. It is looked up once per request
//! and within the tenant, goes on to the same permission check, and its value in the checked
//! body takes the target's current name, so the record the write gives back shows the record
//! linked to. Any other id is ignored and the field's name looked up as if none had been sent:
//! an id answers nothing a name would not, so ids cannot be tried in turn to learn which
//! records exist or what they are called.

use std::collections::HashMap;

use erpcraft_api::{ErrorDetail, LINKS_KEY, Record};
use erpcraft_core::permissions::RecordFacts;
use erpcraft_meta::SqlIdent;
use serde_json::Value;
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
    /// A detail for each of the record's own links whose name the tenant has no record of, in
    /// the order of its columns; refused by `link_guard`, never written.
    pub(crate) missing: Vec<ErrorDetail>,
    /// Every link the rows name, in the order of the table fields and their rows, for
    /// `link_guard` to refuse those naming no record and those the user permissions refuse.
    pub(crate) row_links: Vec<RowLink>,
}

/// A link a child row names: where, to which record type, and the record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowLink {
    /// The path errors name it by (`table[index].field`).
    pub(crate) path: String,
    /// The record type linked to (its table).
    pub(crate) target: SqlIdent,
    /// The id of the record it names; `None` when the tenant has no such record.
    pub(crate) id: Option<i64>,
    /// Whether the stored record already links to that record in this field of some row of the
    /// same table field: a link the caller found there, which the user permissions do not
    /// refuse them to leave or send back.
    pub(crate) is_held: bool,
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

/// Turns the links of `checked`, a body of `shape`, into ids within `tenant`. A name the tenant
/// has no record of is left empty and noted, in [`Resolved::missing`] for the record's own links
/// and in [`Resolved::row_links`] (which lists every link of the rows) for a row's, for the
/// caller to refuse through `link_guard` before anything is written.
///
/// An id the body gives for a link is used only where it tells the caller nothing new: when
/// the record as stored (`before`, `None` for a new record) already links to it in that place,
/// or when its target's current name is the name the field holds. It then takes its target's
/// current name in `checked`. Any other id is ignored and the field's name looked up, exactly
/// as if no id had been sent, so ids cannot be tried one after another to learn which records
/// exist or what they are called.
///
/// # Errors
/// [`RecordError::Database`].
pub(crate) async fn resolve(
    conn: &mut PgConnection,
    shape: &Shape<'_>,
    (tenant, checked, before): (i64, &mut CheckedBody, Option<&Record>),
) -> Result<Resolved, RecordError> {
    let mut resolver = Resolver {
        conn,
        tenant,
        held: HeldLinks::of(before),
        ids: HashMap::new(),
        names: HashMap::new(),
        details: Vec::new(),
        row_links: Vec::new(),
    };
    let (columns, links) = resolver.columns(&shape.columns, &mut checked.columns).await?;
    let mut children = Vec::new();
    for (child, rows) in shape.children.iter().zip(&mut checked.children) {
        children.push(resolver.rows(child, rows).await?);
    }
    Ok(Resolved {
        columns,
        children,
        links,
        missing: resolver.details,
        row_links: resolver.row_links,
    })
}

/// Where a link sits: the path errors name it by, and the table field of its row (`None` for
/// the record's own).
#[derive(Clone, Copy)]
struct Place<'a> {
    path: &'a str,
    table: Option<&'a str>,
}

/// The links a stored record holds, by place: the table field of the row (`None` for the
/// record's own), the field and the linked record's id, as its `_links` and its rows' give
/// them. A row's link is held anywhere in its table field, since a write may move rows.
#[derive(Debug, Default)]
struct HeldLinks(Vec<(Option<String>, String, i64)>);

impl HeldLinks {
    /// The links `before` holds; none for a new record.
    fn of(before: Option<&Record>) -> Self {
        let mut held = Vec::new();
        let Some(before) = before else { return Self(held) };
        Self::collect(before, None, &mut held);
        for (table, value) in before {
            let Value::Array(rows) = value else { continue };
            for row in rows.iter().filter_map(Value::as_object) {
                Self::collect(row, Some(table), &mut held);
            }
        }
        Self(held)
    }

    /// The links in `values`' `_links` (the record, or a row of table field `table`).
    fn collect(
        values: &Record,
        table: Option<&str>,
        held: &mut Vec<(Option<String>, String, i64)>,
    ) {
        let Some(entries) = values.get(LINKS_KEY).and_then(Value::as_object) else { return };
        for (field, entry) in entries {
            if let Some(id) = entry.get("id").and_then(Value::as_i64) {
                held.push((table.map(str::to_owned), field.clone(), id));
            }
        }
    }

    /// Whether the stored record links `field` (of a row of `table`, or its own) to `id`.
    fn holds(&self, table: Option<&str>, field: &str, id: i64) -> bool {
        self.0.iter().any(|(at, name, held)| at.as_deref() == table && name == field && *held == id)
    }
}

/// Looks names and ids up on one connection, each target and name or id once.
struct Resolver<'c> {
    conn: &'c mut PgConnection,
    tenant: i64,
    /// The links the stored record holds, which an id may name.
    held: HeldLinks,
    /// The id found for each target and name.
    ids: HashMap<(String, String), Option<i64>>,
    /// The name found for each target and id.
    names: HashMap<(String, i64), Option<String>>,
    /// A detail for each of the record's own links that names no record.
    details: Vec<ErrorDetail>,
    /// Every link the rows name, with the id found.
    row_links: Vec<RowLink>,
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
            let place = Place { path: &column.field.name, table: None };
            let bound = self.value(column, value, place).await?;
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
                let place = Place { path: &path, table: Some(&child.field.name) };
                values.push(self.value(column, value, place).await?);
            }
            resolved.push(values);
        }
        Ok(resolved)
    }

    /// The value to bind for `value` of `column`; a link's name or id is looked up and what was
    /// found noted against `place`. A link found by id takes its target's name.
    async fn value(
        &mut self,
        column: &Column<'_>,
        value: &mut Checked,
        place: Place<'_>,
    ) -> Result<SqlValue, RecordError> {
        let ColumnKind::Link(target) = &column.kind else {
            return Ok(SqlValue::of(value, None));
        };
        let id = match value {
            Checked::Link(None) => return Ok(SqlValue::Int(None)),
            Checked::Link(Some(name)) => self.lookup(target, name).await?,
            Checked::LinkById { id, name } => {
                let (id, name) = (*id, name.clone());
                let is_held = self.held.holds(place.table, &column.field.name, id);
                let (found, link) = self.by_id(target, (id, name), is_held).await?;
                *value = link;
                found
            }
            _ => return Ok(SqlValue::of(value, None)),
        };
        let is_held = id.is_some_and(|id| self.held.holds(place.table, &column.field.name, id));
        self.note(place, (target, id, is_held));
        Ok(SqlValue::Int(id))
    }

    /// Keeps what `link_guard` decides on for the link at `place` to the record `id` of
    /// `target`: a row's link with what was found, and the record's own (whose ids `columns`
    /// lists) only when it names no record. `is_held` says the stored record holds it there.
    fn note(&mut self, place: Place<'_>, (target, id, is_held): (&SqlIdent, Option<i64>, bool)) {
        if place.table.is_some() {
            let path = place.path.to_owned();
            self.row_links.push(RowLink { path, target: target.clone(), id, is_held });
        } else if id.is_none() {
            self.details.push(missing_link(place.path, target));
        }
    }

    /// The link a body names by `id` under `name`: that record, under its current name, when
    /// the stored record holds it there (`is_held`) or `name` is its current name; otherwise the
    /// record `name` names, the id ignored.
    async fn by_id(
        &mut self,
        target: &SqlIdent,
        (id, name): (i64, String),
        is_held: bool,
    ) -> Result<(Option<i64>, Checked), RecordError> {
        match self.name_of(target, id).await? {
            Some(current) if is_held || current == name => {
                Ok((Some(id), Checked::LinkById { id, name: current }))
            }
            _ => {
                let found = self.lookup(target, &name).await?;
                Ok((found, Checked::Link(Some(name))))
            }
        }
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
