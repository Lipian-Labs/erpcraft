// SPDX-License-Identifier: AGPL-3.0-only
//! Telling database errors apart by kind: a lost serialization race (run it again), the database
//! out of reach (answer `UNAVAILABLE`), or anything else (answer `INTERNAL`).

/// Postgres's SQLSTATE for a serialization failure.
const SERIALIZATION_FAILURE: &str = "40001";

/// Postgres's SQLSTATE for a deadlock, which is retried the same way.
const DEADLOCK_DETECTED: &str = "40P01";

/// The SQLSTATE class of connection exceptions.
const CONNECTION_EXCEPTION_CLASS: &str = "08";

/// SQLSTATEs that mean the server is going away or not taking work: shut down by an
/// administrator, crashed, starting up, out of connections, or a standby refusing a write after
/// a failover moved the primary.
const UNAVAILABLE_STATES: [&str; 5] = ["57P01", "57P02", "57P03", "53300", "25006"];

/// `true` for a serialization failure or a deadlock: the transaction may be run again.
pub(crate) fn is_serialization_failure(error: &sqlx::Error) -> bool {
    sqlstate(error).is_some_and(|code| code == SERIALIZATION_FAILURE || code == DEADLOCK_DETECTED)
}

/// `true` when the database can't be reached or won't take work right now.
pub(crate) fn is_unavailable(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::PoolTimedOut
        | sqlx::Error::PoolClosed
        | sqlx::Error::Io(_)
        | sqlx::Error::Tls(_) => true,
        other => sqlstate(other).is_some_and(|code| {
            code.starts_with(CONNECTION_EXCEPTION_CLASS)
                || UNAVAILABLE_STATES.contains(&code.as_str())
        }),
    }
}

fn sqlstate(error: &sqlx::Error) -> Option<String> {
    error.as_database_error().and_then(|database| database.code()).map(|code| code.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_and_io_failures_are_unavailable() {
        assert!(is_unavailable(&sqlx::Error::PoolTimedOut));
        assert!(is_unavailable(&sqlx::Error::PoolClosed));
        let io = std::io::Error::new(std::io::ErrorKind::ConnectionReset, "reset");
        assert!(is_unavailable(&sqlx::Error::Io(io)));
        assert!(!is_unavailable(&sqlx::Error::RowNotFound));
        assert!(!is_serialization_failure(&sqlx::Error::PoolTimedOut));
    }
}
