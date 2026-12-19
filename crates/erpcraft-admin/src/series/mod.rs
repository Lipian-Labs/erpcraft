// SPDX-License-Identifier: AGPL-3.0-only
//! `series list` and `series set`: the counters of a tenant's numbering series, and setting one
//! forward so the next record named from it gets the number chosen (Frappe's "update series
//! number"), never back to a number already used.

mod report;
mod rule;
mod store;

pub(crate) use report::run;
pub use rule::{BelowUsed, CounterMove, NextNumber, plan_move};
pub use store::{SeriesCounter, SetCounter, list_series, set_series_next};
