// SPDX-License-Identifier: AGPL-3.0-only
//! The statements on `two_factor_secrets` and `two_factor_recovery_codes`
//! (`migrations/20261228090000_two_factor.sql`, the set-up's id in
//! `migrations/20261230090000_two_factor_setup_id.sql`), and the security events this crate
//! writes for them. Each runs on the caller's connection, inside a transaction that set the tenant
//! and, for every write, locked the user's row first.
//!
//! A step and a recovery code are spent by a conditional `UPDATE` that must change one row: two
//! sign-ins with one code wait for each other on the user's row anyway, and should one not, the
//! second finds the step taken or the code used and changes nothing.

use sqlx::PgConnection;

use super::recovery::CODE_HASH_BYTES;
use crate::clock::Timestamp;
use crate::error::AuthError;
use crate::ids::Principal;

/// User `$2` of tenant `$1`'s factor: salt, key id, whether it is confirmed, when it was begun,
/// and its set-up's id (none for a set-up begun before set-ups had one).
const READ_FACTOR: &str = "SELECT salt, key_id, confirmed_at IS NOT NULL, \
            (extract(epoch FROM created_at) * 1000000)::bigint, setup_id::text \
       FROM two_factor_secrets WHERE tenant_id = $1 AND user_id = $2";

/// Takes step `$3` for user `$2` of tenant `$1` if it is newer than the last one taken.
const SPEND_STEP: &str = "UPDATE two_factor_secrets SET last_used_step = $3 \
      WHERE tenant_id = $1 AND user_id = $2 AND confirmed_at IS NOT NULL \
        AND (last_used_step IS NULL OR last_used_step < $3)";

/// Spends user `$2` of tenant `$1`'s unused recovery code with hash `$3` at `$4`.
const SPEND_RECOVERY_CODE: &str = "UPDATE two_factor_recovery_codes \
        SET used_at = greatest(created_at, \
                'epoch'::timestamptz + $4::bigint * interval '1 microsecond') \
      WHERE tenant_id = $1 AND user_id = $2 AND code_hash = $3 AND used_at IS NULL";

const DELETE_UNCONFIRMED: &str = "DELETE FROM two_factor_secrets \
      WHERE tenant_id = $1 AND user_id = $2 AND confirmed_at IS NULL";

/// A new set-up for user `$2` of tenant `$1`, begun at `$5`, with a new random id it gives back.
const INSERT_SETUP: &str = "INSERT INTO two_factor_secrets \
       (tenant_id, user_id, salt, key_id, created_at, setup_id) \
     VALUES ($1, $2, $3, $4, 'epoch'::timestamptz + $5::bigint * interval '1 microsecond', \
             gen_random_uuid()) \
     RETURNING setup_id::text";

/// Confirms user `$2` of tenant `$1`'s set-up at `$4`, taking step `$3`.
const CONFIRM: &str = "UPDATE two_factor_secrets \
        SET confirmed_at = greatest(created_at, \
                'epoch'::timestamptz + $4::bigint * interval '1 microsecond'), \
            last_used_step = $3 \
      WHERE tenant_id = $1 AND user_id = $2 AND confirmed_at IS NULL";

const DELETE_CODES: &str =
    "DELETE FROM two_factor_recovery_codes WHERE tenant_id = $1 AND user_id = $2";

const INSERT_CODE: &str = "INSERT INTO two_factor_recovery_codes \
       (tenant_id, user_id, code_hash, created_at) \
     SELECT s.tenant_id, s.user_id, $3, \
            greatest(s.created_at, 'epoch'::timestamptz + $4::bigint * interval '1 microsecond') \
       FROM two_factor_secrets AS s WHERE s.tenant_id = $1 AND s.user_id = $2";

/// Removes user `$2` of tenant `$1`'s factor (its codes go with it); whether it was confirmed.
const DELETE_FACTOR: &str = "DELETE FROM two_factor_secrets \
      WHERE tenant_id = $1 AND user_id = $2 RETURNING confirmed_at IS NOT NULL";

/// The id of the key user `$2` of tenant `$1`'s factor was set up under, and their unused recovery
/// codes, in one statement so both are of one moment; no row when the factor is not on.
const STATUS: &str = "SELECT s.key_id, \
            (SELECT count(*) FROM two_factor_recovery_codes AS c \
              WHERE c.tenant_id = $1 AND c.user_id = $2 AND c.used_at IS NULL) \
       FROM two_factor_secrets AS s \
      WHERE s.tenant_id = $1 AND s.user_id = $2 AND s.confirmed_at IS NOT NULL";

/// A security event that is the user's own act.
const INSERT_EVENT: &str = "INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
     VALUES ($1, $2, $3, $3)";

/// A user's factor as stored.
pub(crate) struct StoredFactor {
    pub(crate) salt: Vec<u8>,
    pub(crate) key_id: Vec<u8>,
    pub(crate) is_confirmed: bool,
    /// When its set-up was begun.
    pub(crate) created_at: Timestamp,
    /// Its set-up's id, as Postgres writes a UUID; `None` for a set-up begun before set-ups had
    /// one.
    pub(crate) setup_id: Option<String>,
}

/// [`READ_FACTOR`]'s row.
type FactorRow = (Vec<u8>, Vec<u8>, bool, i64, Option<String>);

/// What this crate writes to `security_events` about a user's factor; each is the user's own act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactorEvent {
    Enabled,
    Disabled,
    RecoveryCodeUsed,
    RecoveryCodesReplaced,
}

impl FactorEvent {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "two_factor_enabled",
            Self::Disabled => "two_factor_disabled",
            Self::RecoveryCodeUsed => "recovery_code_used",
            Self::RecoveryCodesReplaced => "recovery_codes_replaced",
        }
    }
}

/// `principal`'s factor, confirmed or being set up; `None` when they have none.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn read_factor(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Option<StoredFactor>, AuthError> {
    let row: Option<FactorRow> = sqlx::query_as(READ_FACTOR)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(salt, key_id, is_confirmed, created_at, setup_id)| {
        let created_at = Timestamp::from_unix_micros(created_at);
        StoredFactor { salt, key_id, is_confirmed, created_at, setup_id }
    }))
}

/// Takes `step` for `principal`'s confirmed factor; `false` when it, or a later one, was taken.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn spend_step(
    conn: &mut PgConnection,
    principal: Principal,
    step: u64,
) -> Result<bool, AuthError> {
    let Ok(step) = i64::try_from(step) else {
        return Ok(false);
    };
    let taken = sqlx::query(SPEND_STEP)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(step)
        .execute(conn)
        .await?;
    Ok(taken.rows_affected() == 1)
}

/// Spends `principal`'s unused recovery code hashing to `hash` at `now`; `false` when they have no
/// such code, or it was used.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn spend_recovery_code(
    conn: &mut PgConnection,
    (principal, hash): (Principal, &[u8; CODE_HASH_BYTES]),
    now: Timestamp,
) -> Result<bool, AuthError> {
    let spent = sqlx::query(SPEND_RECOVERY_CODE)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(hash.as_slice())
        .bind(now.unix_micros())
        .execute(conn)
        .await?;
    Ok(spent.rows_affected() == 1)
}

/// Stores a new set-up for `principal`, replacing one never confirmed: the new set-up's id.
///
/// # Errors
/// [`AuthError::Database`]; [`AuthError::TwoFactorAlreadyOn`] if a confirmed one is there (the
/// caller looked first, under the user's lock, so this is only the key's last word).
pub(crate) async fn insert_setup(
    conn: &mut PgConnection,
    (principal, salt, key_id): (Principal, &[u8], &[u8]),
    now: Timestamp,
) -> Result<String, AuthError> {
    sqlx::query(DELETE_UNCONFIRMED)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .execute(&mut *conn)
        .await?;
    let inserted = sqlx::query_scalar(INSERT_SETUP)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(salt)
        .bind(key_id)
        .bind(now.unix_micros())
        .fetch_one(conn)
        .await;
    match inserted {
        Ok(setup_id) => Ok(setup_id),
        Err(error) if crate::service::is_unique_violation(&error) => {
            Err(AuthError::TwoFactorAlreadyOn)
        }
        Err(error) => Err(AuthError::Database(error)),
    }
}

/// Confirms `principal`'s set-up at `now`, taking `step`; `false` when there was none to confirm.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn confirm(
    conn: &mut PgConnection,
    (principal, step): (Principal, u64),
    now: Timestamp,
) -> Result<bool, AuthError> {
    let Ok(step) = i64::try_from(step) else {
        return Ok(false);
    };
    let confirmed = sqlx::query(CONFIRM)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .bind(step)
        .bind(now.unix_micros())
        .execute(conn)
        .await?;
    Ok(confirmed.rows_affected() == 1)
}

/// Replaces `principal`'s recovery codes with `hashes`, made at `now`.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn replace_codes(
    conn: &mut PgConnection,
    (principal, hashes): (Principal, &[[u8; CODE_HASH_BYTES]]),
    now: Timestamp,
) -> Result<(), AuthError> {
    sqlx::query(DELETE_CODES)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .execute(&mut *conn)
        .await?;
    for hash in hashes {
        sqlx::query(INSERT_CODE)
            .bind(principal.tenant_id.0)
            .bind(principal.user_id.0)
            .bind(hash.as_slice())
            .bind(now.unix_micros())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Removes `principal`'s factor and codes: `Some(true)` when it was on, `Some(false)` when it was
/// only being set up, `None` when there was none.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn delete_factor(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Option<bool>, AuthError> {
    let was_on = sqlx::query_scalar(DELETE_FACTOR)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    Ok(was_on)
}

/// The id of the key `principal`'s factor was set up under and how many recovery codes they have
/// left; `None` when it is not on.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn status(
    conn: &mut PgConnection,
    principal: Principal,
) -> Result<Option<(Vec<u8>, u32)>, AuthError> {
    let row: Option<(Vec<u8>, i64)> = sqlx::query_as(STATUS)
        .bind(principal.tenant_id.0)
        .bind(principal.user_id.0)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(|(key_id, left)| (key_id, u32::try_from(left).unwrap_or(u32::MAX))))
}

/// Writes `event` about `principal`, as their own act.
///
/// # Errors
/// [`AuthError::Database`].
pub(crate) async fn write_event(
    conn: &mut PgConnection,
    principal: Principal,
    event: FactorEvent,
) -> Result<(), AuthError> {
    sqlx::query(INSERT_EVENT)
        .bind(principal.tenant_id.0)
        .bind(event.as_str())
        .bind(principal.user_id.0)
        .execute(conn)
        .await?;
    Ok(())
}
