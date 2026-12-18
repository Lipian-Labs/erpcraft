// SPDX-License-Identifier: AGPL-3.0-only
//! Rate limits kept in Postgres, so the server holds no state: per client address without
//! credentials, per principal, and per principal's writes, in fixed one-minute windows; and the
//! gates that authenticate and count every API request. The agents' endpoint has gates of its own
//! (`crate::mcp`), made of the same counting and refusing.

mod counter;
mod gate;

pub(crate) use counter::{
    Bucket, LIMIT_HEADER, REMAINING_HEADER, RESET_HEADER, RateStatus, WINDOW_SECS,
};
pub(crate) use gate::{
    address_gate, count, is_write, limited, record_gate, refuse_by_address, step,
};
