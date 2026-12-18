// SPDX-License-Identifier: AGPL-3.0-only
//! [`FeedError`]: what can go wrong in the change feed, with its cause kept for the log. A
//! client is only ever told what `super::protocol` makes of it.

use erpcraft_permissions::PermissionError;
use erpcraft_records::RecordError;
use thiserror::Error;

use crate::respond::ServerError;

/// Why the feed could not read, check or send something.
#[derive(Debug, Error)]
pub(crate) enum FeedError {
    /// A query of the feed's own failed.
    #[error("a change-feed query failed")]
    Database(#[source] sqlx::Error),
    /// An audit row holds something its table's rules should have kept out.
    #[error("an audit row's {column} could not be read")]
    Corrupt {
        /// The column at fault.
        column: &'static str,
    },
    /// An audit row's `changes` is not the JSON erpcraft-audit writes.
    #[error("an audit row's changes are not the expected JSON")]
    Changes(#[source] serde_json::Error),
    /// A delete's audit row holds link ids that are not a JSON object.
    #[error("an audit row's link ids are not the expected JSON")]
    LinkIds(#[source] serde_json::Error),
    /// An audit row's time could not be written in ISO 8601.
    #[error("an audit row's time could not be written")]
    Time(#[source] ServerError),
    /// The permission check failed (not a refusal: a refusal is an answer).
    #[error("a permission check failed")]
    Permission(#[source] PermissionError),
    /// The record store failed while checking a single record type's record.
    #[error("the record store failed")]
    Records(#[source] RecordError),
    /// A message could not be written as JSON.
    #[error("a message could not be written as JSON")]
    Encode(#[source] serde_json::Error),
}

impl FeedError {
    /// What a client is told, as the API's own error: `UNAVAILABLE` when the database is out
    /// of reach (as an HTTP request would be answered), `INTERNAL` otherwise. The cause is not
    /// in it; it goes to the log.
    pub(crate) fn for_client(&self) -> ServerError {
        let database = match self {
            Self::Database(error)
            | Self::Permission(PermissionError::Database(error))
            | Self::Records(RecordError::Database(error)) => Some(error),
            _ => None,
        };
        if database.is_some_and(crate::db::is_unavailable) {
            ServerError::NotReady("the change feed can't reach the database")
        } else {
            ServerError::Internal("the change feed failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_api::ErrorCode;

    use super::*;
    use crate::respond::api_error;

    #[test]
    fn the_database_out_of_reach_reads_as_unavailable_and_anything_else_as_internal() {
        let away = FeedError::Database(sqlx::Error::PoolClosed);
        assert_eq!(api_error(&away.for_client()).code, ErrorCode::Unavailable);
        let broken = FeedError::Database(sqlx::Error::RowNotFound);
        assert_eq!(api_error(&broken.for_client()).code, ErrorCode::Internal);
        let corrupt = FeedError::Corrupt { column: "operation" };
        assert_eq!(api_error(&corrupt.for_client()).code, ErrorCode::Internal);
    }
}
