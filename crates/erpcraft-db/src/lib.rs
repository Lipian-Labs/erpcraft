// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's Postgres schema: the migrations and the constraints that keep the books right even
//! when application code is wrong (`docs/plan.md`, "5. The database as the last line").
//!
//! The migrations are plain SQL files in `migrations/`, named `<UTC timestamp>_<topic>.sql`,
//! append-only, and embedded into the binary by [`MIGRATOR`].

use sqlx::migrate::Migrator;

/// Every migration in `migrations/`, in order. Run with `MIGRATOR.run(&pool).await`; each file
/// runs in its own transaction and sqlx refuses to start if an applied file has changed.
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
