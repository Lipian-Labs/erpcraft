// SPDX-License-Identifier: AGPL-3.0-only
//! Values as they are bound: every value of a record reaches Postgres as a parameter, never as
//! text in the query. A date is bound as its `YYYY-MM-DD` text and cast in the statement
//! (`$n::date`), since sqlx is built without a time library here.

use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;

use crate::body::Checked;

/// A query being built.
pub(crate) type PgQuery<'q> = Query<'q, Postgres, PgArguments>;

/// One value to bind, in its column's Postgres type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SqlValue {
    /// `text` and `varchar`, and a date's text (cast in the statement).
    Text(Option<String>),
    /// `bigint`: an int, money in minor units, or a link's target id.
    Int(Option<i64>),
    /// `boolean`.
    Bool(bool),
}

impl SqlValue {
    /// The value of a checked field; `link_id` is the target's id for a link (its name already
    /// resolved), ignored for any other field.
    pub(crate) fn of(checked: &Checked, link_id: Option<i64>) -> Self {
        match checked {
            Checked::Text(text) | Checked::Date(text) => Self::Text(text.clone()),
            Checked::Int(number) | Checked::Money(number) => Self::Int(*number),
            Checked::Bool(flag) => Self::Bool(*flag),
            Checked::Link(_) | Checked::LinkById { .. } => Self::Int(link_id),
        }
    }
}

/// `query` with `value` bound as its next parameter.
pub(crate) fn bind_value(query: PgQuery<'_>, value: SqlValue) -> PgQuery<'_> {
    match value {
        SqlValue::Text(text) => query.bind(text),
        SqlValue::Int(number) => query.bind(number),
        SqlValue::Bool(flag) => query.bind(flag),
    }
}

/// `query` with every value of `values` bound, in order.
pub(crate) fn bind_all(query: PgQuery<'_>, values: Vec<SqlValue>) -> PgQuery<'_> {
    values.into_iter().fold(query, bind_value)
}
