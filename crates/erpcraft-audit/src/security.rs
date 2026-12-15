// SPDX-License-Identifier: AGPL-3.0-only
//! [`record_security_event`]: one row in `security_events` for what changes an account's security
//! without changing a field of its record (so the audit log has no row for it), on the caller's
//! transaction. Today: a password set, as the user's own change or an administrator's reset. The
//! table's other events are an operator's (`operator.rs`, `operator_sign_in.rs`), but for a user's
//! link to the provider, which erpcraft-auth writes with the sign-in that makes it.
//!
//! The row holds the tenant, whose password was set, who set it and the time (the database's);
//! never the password, its hash, its length or anything else derived from it, which
//! [`SecurityEvent`] has no way to carry. The table, its insert-only trigger and its grants are
//! `erpcraft-db`'s `migrations/20261221090000_security_events.sql`.

use erpcraft_auth::{TenantId, UserId};
use sqlx::PgConnection;

use crate::error::AuditLogError;

/// What happened to an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecurityEvent {
    /// A user changed their own password, proving the current one.
    PasswordChanged {
        /// The user, who acted on their own account.
        user: UserId,
    },
    /// An administrator set another user's password.
    PasswordReset {
        /// Whose password was set.
        user: UserId,
        /// Who set it.
        by: UserId,
    },
}

impl SecurityEvent {
    /// The `event` column's value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PasswordChanged { .. } => "password_changed",
            Self::PasswordReset { .. } => PASSWORD_RESET,
        }
    }

    /// Whose account it is, and who acted: the `user_id` and `actor_user_id` columns.
    #[must_use]
    pub const fn users(self) -> (UserId, UserId) {
        match self {
            Self::PasswordChanged { user } => (user, user),
            Self::PasswordReset { user, by } => (user, by),
        }
    }
}

/// The `event` of a password set by someone or something other than its user: an administrator,
/// or an operator at the set-up program (`operator.rs`).
pub(crate) const PASSWORD_RESET: &str = "password_reset";

const INSERT: &str = "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
     VALUES ($1, $2, $3, $4)";

/// Writes `event`, of `tenant`, on `conn`. Call it inside the transaction that makes the change,
/// after the change, so the row commits or rolls back with it.
///
/// # Errors
/// [`AuditLogError::Database`]: among others when a reset names the same user twice, which the
/// table refuses (a user setting their own password is a [`SecurityEvent::PasswordChanged`]).
/// The caller's transaction is then aborted, and must roll back.
pub async fn record_security_event(
    conn: &mut PgConnection,
    tenant: TenantId,
    event: SecurityEvent,
) -> Result<(), AuditLogError> {
    let (user, actor) = event.users();
    sqlx::query(INSERT)
        .bind(tenant.0)
        .bind(event.as_str())
        .bind(user.0)
        .bind(actor.0)
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_made_by_the_user_and_a_reset_by_someone_else() {
        let changed = SecurityEvent::PasswordChanged { user: UserId(7) };
        let own = (UserId(7), UserId(7));
        assert_eq!((changed.as_str(), changed.users()), ("password_changed", own));
        let reset = SecurityEvent::PasswordReset { user: UserId(7), by: UserId(3) };
        assert_eq!((reset.as_str(), reset.users()), ("password_reset", (UserId(7), UserId(3))));
    }
}
