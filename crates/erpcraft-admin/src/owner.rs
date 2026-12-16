// SPDX-License-Identifier: AGPL-3.0-only
//! Transactions that act as `erpcraft_owner`, the role that owns the tenant and user tables, as
//! the migrations do: the search path is pinned to the schema the connecting role sees first,
//! then the role is switched for this transaction only (`SET LOCAL`), so it ends with the
//! transaction, committed or not. Before any of it, [`check_set_up`] makes sure the role may act
//! as the owner and the database holds every migration this program does.
//!
//! The owner is exempt from row-level security (#21), so these transactions see every tenant;
//! the tenant itself is set once it is known (`crate::tenant::find_tenant`), for the functions
//! that check it whoever calls.

use sqlx::postgres::PgPool;
use sqlx::{PgConnection, Postgres, Transaction};

use crate::error::AdminError;
use crate::migrate::read_status;
use crate::privileges::Runner;

/// Pins the search path to the current schema: under another role, `"$user"` names another
/// schema.
const PIN_SEARCH_PATH: &str =
    "SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true)";

/// Acts as the owner role until the transaction ends.
const ACT_AS_OWNER: &str = "SELECT set_config('role', 'erpcraft_owner', true)";

/// Checks that the connecting role may act as `erpcraft_owner` and that the database holds every
/// migration this program embeds, no more and no other.
///
/// # Errors
/// [`AdminError::Privilege`], [`AdminError::NotMigrated`], a migration problem
/// ([`crate::migrate::Status::problem`]), or [`AdminError::Database`].
pub(crate) async fn check_set_up(pool: &PgPool) -> Result<(), AdminError> {
    let mut conn = pool.acquire().await.map_err(AdminError::database("taking a connection"))?;
    Runner::read(&mut conn).await?.check_can_set_up()?;
    let status = read_status(&mut conn).await?;
    if let Some(problem) = status.problem() {
        return Err(problem);
    }
    match status.pending() {
        0 => Ok(()),
        pending => Err(AdminError::NotMigrated { pending }),
    }
}

/// A transaction acting as `erpcraft_owner`. The caller checked first that the role may
/// ([`crate::privileges::Runner::check_can_set_up`]).
///
/// # Errors
/// [`AdminError::Database`].
pub(crate) async fn begin_as_owner(
    pool: &PgPool,
) -> Result<Transaction<'static, Postgres>, AdminError> {
    let mut tx = pool.begin().await.map_err(AdminError::database("starting a transaction"))?;
    act_as_owner(&mut tx).await?;
    Ok(tx)
}

async fn act_as_owner(conn: &mut PgConnection) -> Result<(), AdminError> {
    sqlx::query(PIN_SEARCH_PATH)
        .execute(&mut *conn)
        .await
        .map_err(AdminError::database("pinning the search path"))?;
    sqlx::query(ACT_AS_OWNER)
        .execute(&mut *conn)
        .await
        .map_err(AdminError::database("switching to role erpcraft_owner"))?;
    Ok(())
}
