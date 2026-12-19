// SPDX-License-Identifier: AGPL-3.0-only
//! Loading what the decision reads from Postgres: who asks (`actor`), the tenant's rules for a
//! record type (`rules`) and one record's facts (`record`). Private to the crate: only the calls
//! in `guard` use them, so nothing loads part of a decision and skips the rest.

mod actor;
mod record;
mod rules;

pub(crate) use actor::{load_actor, load_user_permissions};
pub use record::RecordKey;
pub(crate) use record::{load_record, load_records};
pub(crate) use rules::{load_all_rules, load_rules};
