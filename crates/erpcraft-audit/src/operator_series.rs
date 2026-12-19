// SPDX-License-Identifier: AGPL-3.0-only
//! [`record_series_counter_set_by_operator`]: the audit row of an [`Operator`] setting the
//! counter of a tenant's numbering series forward (#25), so the next record named from it gets the
//! number they chose (the set-up program's `series set`).
//!
//! A counter is a row of `numbering_series` (`erpcraft-db`'s
//! `migrations/20261213090000_numbering_series.sql`), not a record of a record type, so there is
//! no definition to diff by, as for a tenant's own row (`crate::operator`). The row is a `change`
//! of record type [`SERIES_RECORD_TYPE`], the table's name, which no record type can take: its
//! generated table would be that table. A counter has no id of its own, so the row's record id is
//! the tenant's, as a tenant's row has, and its record name is the prefix the counter is kept by
//! (what the operator typed, and what a Frappe user knows a series' counter by). The one field
//! that changed is `current`, the last number given out, from what it was to what it is now; the
//! pattern goes in the row too, as `series`, unchanged, so the row names the counter whole even
//! where two patterns share a prefix.
//!
//! Only the tables' owner can move a counter other than one step at a time (the application may
//! only call `numbering_series_next`), so only an operator's row says a counter was set.

use erpcraft_auth::TenantId;
use erpcraft_core::audit::{Changes, FieldChange, Operation};
use serde_json::Value;
use sqlx::PgConnection;

use crate::error::AuditLogError;
use crate::operator::Operator;

/// The `record_type` of a counter's row: the name of its table.
pub const SERIES_RECORD_TYPE: &str = "numbering_series";

/// The field of a counter that a set changes: the last number given out.
const CURRENT_FIELD: &str = "current";
/// The field that names the counter's pattern, which a set never changes.
const SERIES_FIELD: &str = "series";

const INSERT: &str = "INSERT INTO audit_log \
     (tenant_id, record_type, record_id, record_name, operation, system_actor, os_user, changes) \
     VALUES ($1, $2, $1, $3, $4, $5, $6, $7::jsonb)";

/// A counter an operator set forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeriesCounterSet<'set> {
    /// The counter's tenant.
    pub tenant: TenantId,
    /// The series pattern, as stored (`SINV-.YYYY.-.#####`).
    pub series: &'set str,
    /// The prefix the counter is kept by (`SINV-2026-`).
    pub prefix: &'set str,
    /// The last number given out before the set.
    pub from: i64,
    /// The last number given out now: the next record gets the one after it.
    pub to: i64,
}

/// Writes the audit row of `operator` setting the counter `set` names, on `conn`. Call it inside
/// the transaction that sets the counter, after the update, so the row commits or rolls back with
/// it.
///
/// # Errors
/// [`AuditLogError::Json`] or [`AuditLogError::Database`] (the caller's transaction is then
/// aborted, and must roll back).
pub async fn record_series_counter_set_by_operator(
    conn: &mut PgConnection,
    set: &SeriesCounterSet<'_>,
    operator: &Operator,
) -> Result<(), AuditLogError> {
    sqlx::query(INSERT)
        .bind(set.tenant.0)
        .bind(SERIES_RECORD_TYPE)
        .bind(set.prefix)
        .bind(Operation::Change.as_str())
        .bind(operator.program())
        .bind(operator.os_user())
        .bind(counter_changes(set)?)
        .execute(conn)
        .await?;
    Ok(())
}

/// What setting the counter changed, as the row's JSON: `current` from the old number to the new
/// one, with the pattern beside it.
fn counter_changes(set: &SeriesCounterSet<'_>) -> Result<String, AuditLogError> {
    let current = FieldChange::Value {
        field: CURRENT_FIELD.to_owned(),
        old: Value::from(set.from),
        new: Value::from(set.to),
    };
    let series = FieldChange::Value {
        field: SERIES_FIELD.to_owned(),
        old: Value::from(set.series),
        new: Value::from(set.series),
    };
    Ok(serde_json::to_string(&Changes { fields: vec![current, series], ..Changes::default() })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_counter_changes_its_last_number_beside_its_pattern() {
        let set = SeriesCounterSet {
            tenant: TenantId(2),
            series: "SINV-.YYYY.-.#####",
            prefix: "SINV-2026-",
            from: 41,
            to: 1_041,
        };
        let expected = concat!(
            r#"{"fields":[{"kind":"value","field":"current","old":41,"new":1041},"#,
            r#"{"kind":"value","field":"series","#,
            r#""old":"SINV-.YYYY.-.#####","new":"SINV-.YYYY.-.#####"}],"#,
            r#""rows":[]}"#
        );
        assert_eq!(counter_changes(&set).unwrap(), expected);
    }
}
