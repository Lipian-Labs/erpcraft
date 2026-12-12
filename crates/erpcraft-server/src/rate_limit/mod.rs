// SPDX-License-Identifier: AGPL-3.0-only
//! Rate limits kept in Postgres, so the server holds no state: per client address without
//! credentials, per principal, and per principal's writes, in fixed one-minute windows; and the
//! gates that authenticate and count every API request.

mod counter;
mod gate;

pub(crate) use counter::WINDOW_SECS;
pub(crate) use gate::{address_gate, record_gate};
