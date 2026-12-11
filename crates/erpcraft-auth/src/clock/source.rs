// SPDX-License-Identifier: AGPL-3.0-only
//! Where the service reads the time. The rules (`crate::limits`, `crate::session::status`) never
//! read it: they take the time as an argument, and the service asks its [`Clock`] once per call,
//! so tests move a fake clock instead of sleeping.

use std::time::SystemTime;

use super::timestamp::Timestamp;

/// A source of the current time.
pub trait Clock: Send + Sync {
    /// The current time.
    fn now(&self) -> Timestamp;
}

/// The operating system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_system_time(SystemTime::now())
    }
}
