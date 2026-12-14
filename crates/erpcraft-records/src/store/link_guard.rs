// SPDX-License-Identifier: AGPL-3.0-only
//! The second permission check of a write that resolves links (create, replace, update), asked
//! with the values the record will have, and the refusal of its links.
//!
//! A link naming a record the tenant does not have, and a link to a record the caller's user
//! permissions refuse, are answered alike: [`RecordError::Invalid`] naming the field, in the same
//! words ([`missing_link`]), so a caller can't tell an existing record of the linked type from a
//! missing one. That holds for the record's own links and for the links in its child rows
//! (`lines[1].company`), by name and by id (#89). Every such link is named at once, whichever of
//! the two it is, the record's own in the order of its columns and then the rows' in the order
//! of the rows:
//!
//! - The decision (`erpcraft_core::permissions`) names the first refused link only. So it is
//!   asked again with that link emptied (an empty link always passes), until it allows the record
//!   or refuses it for another reason; each round empties one more link field, so there are at
//!   most as many rounds as the record has link fields, plus one. Names not found are empty
//!   already, so they never change the answer.
//! - The decision reads the record's own links, not its rows'. Once it allows the record, each
//!   link a row names is asked about on its own (`Policy::allows_row_link`): the user
//!   permissions that apply on the record's type must allow the linked record, as ERPNext
//!   applies them to the link fields of child tables. A row's link the stored record already
//!   holds (in that field of some row of the same table field) is not asked about: the caller
//!   found it there and can read it, so a user who may write the record can still save it, and
//!   only the links they add or change are checked.
//! - What the decision reads is loaded once (`erpcraft_permissions::load_policy`: the user's
//!   roles, their user permissions, the tenant's rules for the record type) and every round and
//!   every row's link is decided in memory, so the queries are the same three whichever links
//!   are refused or missing, in the record or in its rows: neither their count nor the time they
//!   take says which linked records exist.
//! - Every other refusal (no rule granting the operation, owner-only rules, a user restricted to
//!   some records of this record type) comes before the decision looks at links and does not
//!   depend on them, the rows' included: it is returned as it is, even when a link names no
//!   record, so it says nothing about the linked records either.
//! - All of this runs before a series number is taken and before the insert or update, as the
//!   single check before it did.

use erpcraft_api::ErrorDetail;
use erpcraft_core::permissions::{RecordFacts, Refusal};
use erpcraft_meta::{PermissionType, Schema};
use erpcraft_permissions::{PermissionError, Policy, load_policy};
use sqlx::PgConnection;

use super::links::{Resolved, RowLink, missing_link};
use crate::error::RecordError;
use crate::scope::Scope;
use crate::shape::{ColumnKind, Shape};

/// A write's second check: who asks to do what, to a record of `shape` whose links are
/// `resolved`, starting from `base` (no id for a new record or a single one, else its id).
pub(crate) struct LinkCheck<'a> {
    /// Who asks, on which record type.
    pub(crate) scope: Scope<'a>,
    /// Create or write.
    pub(crate) operation: PermissionType,
    /// The record type's shape.
    pub(crate) shape: &'a Shape<'a>,
    /// The body's links as ids, the record's own and its rows', and the names not found.
    pub(crate) resolved: &'a Resolved,
    /// The record's facts before its links are added.
    pub(crate) base: RecordFacts,
}

/// Refuses unless `check.scope.principal` may do `check.operation` to the record with its new
/// link values, and every link, its own and its rows', names a record the caller may have.
///
/// # Errors
/// [`RecordError::Refused`] for a refusal that does not depend on the links,
/// [`RecordError::Invalid`] naming every link, of the record and then of its rows, that names no
/// record or one the user permissions refuse (and nothing else), [`RecordError::NotFound`] or
/// [`RecordError::Database`].
pub(crate) async fn allow_links(
    conn: &mut PgConnection,
    schema: &Schema,
    check: LinkCheck<'_>,
) -> Result<(), RecordError> {
    let principal = check.scope.principal;
    let policy = load_policy(conn, schema, (principal, check.scope.record_type)).await?;
    let facts = check.resolved.facts(check.base.clone());
    let restricted = restricted_links(&policy, (&check, facts))?;
    let rows =
        refused_rows(&check.resolved.row_links, |target, id| policy.allows_row_link(target, id));
    let missing: Vec<ErrorDetail> = check.resolved.missing.iter().cloned().chain(rows).collect();
    let details = refused_links(check.shape, &missing, &restricted);
    if details.is_empty() { Ok(()) } else { Err(RecordError::Invalid(details)) }
}

/// The record's own link fields the user permissions refuse: `policy` asked about `facts` again
/// with each link it names emptied, at most once per link field of the record, in memory. `Ok`
/// once it allows the record.
///
/// # Errors
/// [`RecordError::Refused`] for any other refusal.
fn restricted_links(
    policy: &Policy<'_>,
    (check, mut facts): (&LinkCheck<'_>, RecordFacts),
) -> Result<Vec<String>, RecordError> {
    let link_fields = check.resolved.link_count();
    let mut restricted: Vec<String> = Vec::new();
    loop {
        match policy.decide(check.operation, &facts) {
            Ok(()) => return Ok(restricted),
            Err(PermissionError::Refused(Refusal::RestrictedLink { field }))
                if restricted.len() < link_fields && !restricted.contains(&field) =>
            {
                facts = facts.link(&field, None);
                restricted.push(field);
            }
            Err(other) => return Err(RecordError::from(other)),
        }
    }
}

/// One detail per link of `rows`, in their order, that names no record or one the user
/// permissions refuse (`is_allowed`, asked with the linked record type and the record's id), in
/// the same words. A link the stored record already holds is never refused. Every link is
/// decided in memory, whatever the others hold.
fn refused_rows(rows: &[RowLink], is_allowed: impl Fn(&str, i64) -> bool) -> Vec<ErrorDetail> {
    rows.iter()
        .filter(|link| !link.is_held)
        .filter(|link| !link.id.is_some_and(|id| is_allowed(link.target.as_str(), id)))
        .map(|link| missing_link(&link.path, &link.target))
        .collect()
}

/// One detail per link of `shape` that names no record or one the user permissions refuse
/// (`restricted`, for the record's own): the record's own in the order of its columns, then the
/// rows' (`missing`'s details whose path is no column's name, in their order: the refused links
/// of the rows, as [`refused_rows`] gives them).
fn refused_links(
    shape: &Shape<'_>,
    missing: &[ErrorDetail],
    restricted: &[String],
) -> Vec<ErrorDetail> {
    let is_missing = |path: &str| missing.iter().any(|detail| detail.field == path);
    let own = shape.columns.iter().filter_map(|column| {
        let ColumnKind::Link(target) = &column.kind else { return None };
        let name = column.field.name.as_str();
        let refused = is_missing(name) || restricted.iter().any(|field| field == name);
        refused.then(|| missing_link(name, target))
    });
    let is_column = |path: &str| shape.columns.iter().any(|column| column.field.name == path);
    let rows = missing.iter().filter(|detail| !is_column(&detail.field)).cloned();
    own.chain(rows).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::tests::sample_schema;

    /// The detail a link at `path` to a `party` the caller can't have is refused with, written
    /// out by hand.
    fn no_party(path: &str) -> ErrorDetail {
        ErrorDetail { field: path.to_owned(), issue: "names no `party` record".to_owned() }
    }

    #[test]
    fn a_missing_and_a_refused_link_read_alike_in_column_order() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let missing = [no_party("currency"), no_party("lines[1].party")];
        let restricted = ["party".to_owned()];
        assert_eq!(
            refused_links(&shape, &missing, &restricted),
            [no_party("party"), no_party("currency"), no_party("lines[1].party")]
        );
    }

    #[test]
    fn a_rows_link_missing_or_refused_reads_alike_in_row_order() {
        const ALLOWED: i64 = 1;
        const REFUSED: i64 = 2;
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let lines = shape.children.first().unwrap();
        let ColumnKind::Link(party) = &lines.columns.first().unwrap().kind else {
            panic!("the rows' first column is their link to a party");
        };
        let link = |path: &str, id: Option<i64>| RowLink {
            path: path.to_owned(),
            target: party.clone(),
            id,
            is_held: false,
        };
        let rows = [
            link("lines[0].party", Some(REFUSED)),
            link("lines[1].party", Some(ALLOWED)),
            link("lines[2].party", None),
        ];
        let is_allowed = |target: &str, id: i64| target == "party" && id == ALLOWED;
        let refused = refused_rows(&rows, is_allowed);
        assert_eq!(refused, [no_party("lines[0].party"), no_party("lines[2].party")]);
        assert_eq!(refused_rows(&rows, |_, _| true), [no_party("lines[2].party")]);
        // A link the stored record already holds is left alone, refused or not.
        let held = RowLink { is_held: true, ..link("lines[0].party", Some(REFUSED)) };
        assert_eq!(refused_rows(&[held], is_allowed), []);
        // After the record's own, in the order of the rows.
        assert_eq!(
            refused_links(&shape, &refused, &["party".to_owned()]),
            [no_party("party"), no_party("lines[0].party"), no_party("lines[2].party")]
        );
    }

    #[test]
    fn the_same_link_missing_or_refused_gives_the_same_detail() {
        let schema = sample_schema();
        let shape = Shape::of(&schema, "order").unwrap();
        let as_missing = refused_links(&shape, &[no_party("party")], &[]);
        let as_refused = refused_links(&shape, &[], &["party".to_owned()]);
        assert_eq!(as_missing, as_refused);
        assert_eq!(as_missing, [no_party("party")]);
        assert!(refused_links(&shape, &[], &[]).is_empty());
    }
}
