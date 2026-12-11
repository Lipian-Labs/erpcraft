// SPDX-License-Identifier: AGPL-3.0-only
//! The database's own refusals of a write, as errors a client can act on: a unique key is a
//! [`RecordError::Conflict`] naming the field, a record still linked to cannot be deleted, a
//! check tied to a field is [`RecordError::Invalid`] naming it. The checks in `body` refuse most
//! of these first; these are the last line (`docs/plan.md`, "The database as the last line").
//!
//! A constraint is tied to a field by its name, as Postgres and the migrations name them:
//! `<table>_tenant_id_<column>_key` for a unique key, `<table>_<column>_check` for a generated
//! check, `<table>_<column>_<rule>` for the migrations' own (`company_abbr_trimmed`). A
//! constraint of a child table is tied to its table field. The texts never carry SQL or values.

use erpcraft_api::ErrorDetail;
use sqlx::postgres::PgDatabaseError;

use crate::body::detail;
use crate::error::{RecordError, sqlstate};
use crate::policy::Operation;
use crate::shape::Shape;

const UNIQUE_VIOLATION: &str = "23505";
const FOREIGN_KEY_VIOLATION: &str = "23503";
const CHECK_VIOLATION: &str = "23514";
const RESTRICT_VIOLATION: &str = "23001";
const NOT_NULL_VIOLATION: &str = "23502";
const STRING_TOO_LONG: &str = "22001";

/// The column every per-tenant unique key starts with, in the names Postgres gives them.
const TENANT_PREFIX: &str = "tenant_id_";

/// The key the record's name is reported under.
const NAME_KEY: &str = "name";

/// What the database said, as far as a client may know it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Refusal<'e> {
    /// The SQLSTATE.
    pub(crate) code: &'e str,
    /// The table refused, if the error names one.
    pub(crate) table: Option<&'e str>,
    /// The constraint, if the error names one.
    pub(crate) constraint: Option<&'e str>,
    /// The column, for a `NOT NULL` refusal.
    pub(crate) column: Option<&'e str>,
}

/// `error`, from a write of `shape` during `operation`, as a [`RecordError`]: a refusal a client
/// can act on becomes [`RecordError::RefusedByDatabase`], which keeps `error` as its source.
pub(crate) fn map_write_error(
    error: sqlx::Error,
    shape: &Shape<'_>,
    operation: Operation,
) -> RecordError {
    let Some(code) = sqlstate(&error) else {
        return RecordError::Database(error);
    };
    let mapped = error.as_database_error().and_then(|database| {
        let column =
            database.try_downcast_ref::<PgDatabaseError>().and_then(PgDatabaseError::column);
        let refusal = Refusal {
            code: &code,
            table: database.table(),
            constraint: database.constraint(),
            column,
        };
        refusal_error(shape, refusal, operation)
    });
    match mapped {
        Some(refusal) => {
            RecordError::RefusedByDatabase { refusal: Box::new(refusal), cause: error }
        }
        None => RecordError::Database(error),
    }
}

/// The error for `refusal`, or `None` when it is not one a client can act on.
pub(crate) fn refusal_error(
    shape: &Shape<'_>,
    refusal: Refusal<'_>,
    operation: Operation,
) -> Option<RecordError> {
    let field = field_at_fault(shape, refusal);
    let invalid = |issue: &str| {
        RecordError::Invalid(field.iter().map(|field| detail(field, issue)).collect())
    };
    let error = match refusal.code {
        UNIQUE_VIOLATION => RecordError::Conflict(match &field {
            Some(field) => format!("`{field}` is already used by another record."),
            None => "The record collides with another record of its record type.".to_owned(),
        }),
        FOREIGN_KEY_VIOLATION if operation == Operation::Delete => RecordError::Conflict(
            "Other records still link to this record, so it cannot be deleted.".to_owned(),
        ),
        FOREIGN_KEY_VIOLATION => RecordError::Conflict(
            "A record this one links to was removed meanwhile; try again.".to_owned(),
        ),
        CHECK_VIOLATION if field.is_none() && operation == Operation::Delete => {
            RecordError::Conflict("A rule of the record type keeps this record.".to_owned())
        }
        CHECK_VIOLATION => invalid("is refused by a rule of the record type"),
        NOT_NULL_VIOLATION => invalid("is required"),
        RESTRICT_VIOLATION => {
            RecordError::Conflict("A rule of the record type refuses this change.".to_owned())
        }
        STRING_TOO_LONG => RecordError::Invalid(Vec::<ErrorDetail>::new()),
        _ => return None,
    };
    Some(error)
}

/// The field a refusal is tied to, if it can be told: the column of a `NOT NULL`, the field a
/// constraint of the record's table names, or the table field whose rows' table it is.
fn field_at_fault(shape: &Shape<'_>, refusal: Refusal<'_>) -> Option<String> {
    let table = refusal.table?;
    if let Some(child) = shape.children.iter().find(|child| child.table.as_str() == table) {
        return Some(child.field.name.clone());
    }
    if table != shape.table.as_str() {
        return None;
    }
    let names = || shape.columns.iter().map(|column| column.field.name.as_str()).chain([NAME_KEY]);
    if let Some(column) = refusal.column {
        return names().find(|name| *name == column).map(str::to_owned);
    }
    constraint_field(table, refusal.constraint?, names())
}

/// The field (one of `names`) that constraint `constraint` of `table` is named after: the
/// longest that follows the table's name (and `tenant_id_`, for a unique key) as a whole word.
pub(crate) fn constraint_field<'n>(
    table: &str,
    constraint: &str,
    names: impl Iterator<Item = &'n str>,
) -> Option<String> {
    let rest = constraint.strip_prefix(table)?.strip_prefix('_')?;
    let rest = rest.strip_prefix(TENANT_PREFIX).unwrap_or(rest);
    names
        .filter(|name| {
            rest.strip_prefix(name).is_some_and(|after| after.is_empty() || after.starts_with('_'))
        })
        .max_by_key(|name| name.len())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use erpcraft_core::platform_schema;

    use super::*;

    fn company_names() -> Vec<&'static str> {
        vec!["company_name", "abbr", "country", "default_currency", "parent_company", "name"]
    }

    #[test]
    fn constraints_are_tied_to_the_field_they_are_named_after() {
        let names = company_names();
        for (constraint, field) in [
            ("company_tenant_id_abbr_key", "abbr"),
            ("company_tenant_id_company_name_key", "company_name"),
            ("company_tenant_id_name_key", "name"),
            ("company_abbr_trimmed", "abbr"),
            ("company_parent_company_check", "parent_company"),
        ] {
            let found = constraint_field("company", constraint, names.iter().copied());
            assert_eq!(found.as_deref(), Some(field), "{constraint}");
        }
    }

    #[test]
    fn a_constraint_named_after_no_field_is_tied_to_none() {
        let names = company_names();
        for constraint in ["company_pkey", "role_standard_enabled", "company_abbreviation_x"] {
            assert_eq!(constraint_field("company", constraint, names.iter().copied()), None);
        }
    }

    fn refusal(code: &'static str, constraint: Option<&'static str>) -> Refusal<'static> {
        Refusal { code, table: Some("company"), constraint, column: None }
    }

    #[test]
    fn refusals_become_errors_a_client_can_act_on() {
        let schema = platform_schema().unwrap();
        let shape = Shape::of(&schema, "company").unwrap();
        let taken = refusal(UNIQUE_VIOLATION, Some("company_tenant_id_abbr_key"));
        assert!(matches!(
            refusal_error(&shape, taken, Operation::Create),
            Some(RecordError::Conflict(text)) if text == "`abbr` is already used by another record."
        ));
        let linked = refusal(FOREIGN_KEY_VIOLATION, Some("company_tenant_id_parent_company_fkey"));
        assert!(matches!(
            refusal_error(&shape, linked, Operation::Delete),
            Some(RecordError::Conflict(_))
        ));
        let trimmed = refusal(CHECK_VIOLATION, Some("company_abbr_trimmed"));
        let Some(RecordError::Invalid(details)) = refusal_error(&shape, trimmed, Operation::Change)
        else {
            panic!("a check tied to a field is invalid");
        };
        assert_eq!(details.first().map(|d| d.field.as_str()), Some("abbr"));
        assert!(refusal_error(&shape, refusal("42501", None), Operation::Change).is_none());
    }
}
