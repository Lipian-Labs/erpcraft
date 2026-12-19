// SPDX-License-Identifier: AGPL-3.0-only
//! What `series list` and `series set` ask for, once read.

use crate::series::NextNumber;

/// What `series` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeriesCommand {
    /// `series list --tenant <name>`.
    List {
        /// The tenant's name.
        tenant: String,
    },
    /// `series set --tenant <name> --prefix <prefix> [--series <pattern>] --next <n>`.
    Set(SeriesSetRequest),
}

/// `series set`'s options: which counter, and the number the next record named from it gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesSetRequest {
    /// The tenant's name.
    pub tenant: String,
    /// The prefix the counter is kept by, as `series list` shows it (`SINV-2026-`).
    pub prefix: String,
    /// The series pattern (`SINV-.YYYY.-.#####`), needed only where two patterns share the
    /// prefix.
    pub series: Option<String>,
    /// The number the next record gets.
    pub next: NextNumber,
}
