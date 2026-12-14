// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's Postgres schema: the migrations and the constraints that keep the books right even
//! when application code is wrong (`docs/plan.md`, "5. The database as the last line").
//!
//! The migrations are plain SQL files in `migrations/`, named `<UTC timestamp>_<topic>.sql`,
//! append-only, and embedded into the binary by [`MIGRATOR`].
//!
//! [`check_tls`] is the rule both programs that connect apply to their database URL: a connection
//! that leaves this machine must name its `sslmode` (the [`endpoint`] module).

pub mod endpoint;

pub use endpoint::{HOST_ADDRESS_VAR, RemoteEndpoint, TlsCheckError, check_tls};

use sqlx::migrate::Migrator;

/// Every migration in `migrations/`, in order. Run with `MIGRATOR.run(&pool).await`; each file
/// runs in its own transaction and sqlx refuses to start if an applied file has changed.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
