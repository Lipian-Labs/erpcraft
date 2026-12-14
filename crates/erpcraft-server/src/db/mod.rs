// SPDX-License-Identifier: AGPL-3.0-only
//! The database as the server uses it: the database URL under the TLS rule, the self-healing
//! pool, transactions at the right isolation, the retry wait, and telling errors apart by
//! SQLSTATE.

mod pool;
mod sqlstate;
mod transaction;
mod url;

pub use pool::connect_lazy;
pub(crate) use sqlstate::{is_serialization_failure, is_unavailable};
pub(crate) use transaction::{begin_read_only, begin_serializable, retry_delay};
pub use url::{DatabaseUrlError, database_options};
