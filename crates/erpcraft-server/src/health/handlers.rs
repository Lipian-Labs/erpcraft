// SPDX-License-Identifier: AGPL-3.0-only
//! Health and readiness, for whatever switches traffic between servers (`docs/plan.md`,
//! "Deployment and high availability"). Both are outside `/api/v1`, need no credentials and are
//! not rate-limited, and both answer the envelope.
//!
//! - `GET /healthz`: the process is up and answering. It never touches the database, so a
//!   database failover does not get healthy servers restarted.
//! - `GET /readyz`: the database answers within the readiness timeout, it holds every migration
//!   this binary embeds, and row-level security binds the pool's role. Otherwise
//!   `503 UNAVAILABLE`, so traffic goes elsewhere until the database (or its migration step)
//!   catches up, or the server is connected as it should be.
//!
//! Tenant isolation in Postgres (#21) holds only for a role the policies bind. A server connected
//! as a superuser, as the tables' owner or as a role with `BYPASSRLS` would run with no isolation
//! but the server's own `WHERE tenant_id`, and nothing would say so; so readiness asks
//! `row_security_active('tenants')` for the pool's role, after the migrations (the policies come
//! with one), and a server that is exempt is never ready, the log saying why.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use erpcraft_db::MIGRATOR;
use serde::Serialize;

use crate::app::AppState;
use crate::edge::RequestId;
use crate::respond::{ServerError, error_response, ok_response};

/// The liveness route.
const HEALTH_PATH: &str = "/healthz";

/// The readiness route.
const READY_PATH: &str = "/readyz";

/// The newest migration applied successfully (the application role is granted `SELECT` on
/// sqlx's table by `20261216090000_api_idempotency_and_rate_limits.sql`).
const APPLIED_VERSION: &str =
    "SELECT coalesce(max(version), 0) FROM _sqlx_migrations WHERE success";

/// Whether row-level security applies to the current role on `tenants`: false for a superuser,
/// the table's owner and a role with `BYPASSRLS`.
const ROW_SECURITY_ACTIVE: &str = "SELECT row_security_active('tenants')";

/// Why a server whose role is exempt from row-level security is not ready.
const NO_ISOLATION: &str = "the database role is exempt from row-level security, so tenants \
     would not be isolated: connect as a role that acts as erpcraft_app, not as a superuser, the \
     tables' owner or a role with BYPASSRLS";

/// What a health route answers with.
#[derive(Debug, Serialize)]
struct Health {
    /// `ok` or `ready`.
    status: &'static str,
}

/// The two health routes.
pub(crate) fn health_routes() -> Router<AppState> {
    Router::new().route(HEALTH_PATH, get(healthz)).route(READY_PATH, get(readyz))
}

async fn healthz(request_id: RequestId) -> Response {
    ok_response(StatusCode::OK, Health { status: "ok" }, &request_id)
}

async fn readyz(State(state): State<AppState>, request_id: RequestId) -> Response {
    let timeout = state.config().readiness_timeout;
    let checked = match tokio::time::timeout(timeout, check(&state)).await {
        Ok(checked) => checked,
        Err(_elapsed) => Err(ServerError::NotReady("the database did not answer in time")),
    };
    match checked {
        Ok(()) => ok_response(StatusCode::OK, Health { status: "ready" }, &request_id),
        Err(error) => error_response(&error, &request_id),
    }
}

async fn check(state: &AppState) -> Result<(), ServerError> {
    let applied: i64 = sqlx::query_scalar(APPLIED_VERSION)
        .fetch_one(state.pool())
        .await
        .map_err(ServerError::ReadinessFailed)?;
    if applied < embedded_version() {
        return Err(ServerError::NotReady("the database lacks migrations this binary embeds"));
    }
    let isolated: bool = sqlx::query_scalar(ROW_SECURITY_ACTIVE)
        .fetch_one(state.pool())
        .await
        .map_err(ServerError::ReadinessFailed)?;
    if !isolated {
        return Err(ServerError::NotReady(NO_ISOLATION));
    }
    Ok(())
}

/// The newest migration this binary embeds.
fn embedded_version() -> i64 {
    MIGRATOR.iter().map(|migration| migration.version).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binary_embeds_this_crates_migration() {
        assert!(embedded_version() >= 20_261_216_090_000);
    }
}
