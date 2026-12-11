// SPDX-License-Identifier: AGPL-3.0-only
//! The migration between two versions of a schema: [`alter_tables`] diffs two checked schemas
//! and writes the `CREATE TABLE`, `ALTER TABLE` and `DROP TABLE` statements between them, so that
//! every migration applied in order ends in the same tables as [`crate::create_tables`] run on the
//! newest definitions.

mod columns;
mod field_sql;
mod names;
mod options;
mod plan;
mod tables;

pub use options::{AlterOptions, DataLoss, Fill, FillValue, Literal};
pub use plan::alter_tables;
