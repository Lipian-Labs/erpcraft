// SPDX-License-Identifier: AGPL-3.0-only
//! How long the tries of one call have taken, for the retry deadline
//! ([`crate::RetryPolicy::max_elapsed`]). The transport asks an [`Elapsed`] before each wait and
//! again after it, so its tests give it set answers instead of a clock.
//!
//! Two clocks are read and the larger time taken counts ([`longer_of`]):
//!
//! - A monotonic clock, which never goes backwards: natively `std::time::Instant`; in a browser
//!   (where `Instant::now` panics, `wasm32-unknown-unknown` having no clock of its own) the page's
//!   or the worker's `performance.now()`, read through `js-sys` (already a dependency for the
//!   change feed) rather than a crate added for it. A monotonic clock may stop while the machine
//!   is suspended: `Instant` does on Linux (`CLOCK_MONOTONIC`), and whether `performance.now()`
//!   does depends on the browser.
//! - The wall clock, which keeps counting through a suspend: natively `SystemTime`, in a browser
//!   `Date.now()`. It counts only forwards from the call's start: a wall clock set backwards adds
//!   nothing, so it can never make the time taken shorter than the monotonic clock's. A wall
//!   clock set forwards makes it longer and ends the retries early, which is the safe direction
//!   (a retry sent too late can apply a write twice; one not sent returns the failure).
//!
//! Without a monotonic clock (a browser without `performance.now()`) the time is not measured
//! (`None`), even if the wall clock can be read, and the transport sends the first try only and
//! returns its outcome, never retrying automatically.

use std::time::Duration;

/// How long the tries of one call have taken since the first began.
pub(crate) trait Elapsed {
    /// The time since the call's first try began, or `None` if it cannot be measured.
    fn elapsed(&self) -> Option<Duration>;
}

/// The time a call has taken, from its `monotonic` clock's reading and its `wall` clock's (`None`
/// for a wall clock that went backwards or cannot be read): the larger of the two, or `None` when
/// there is no monotonic reading, as the wall clock alone could be moved either way.
pub(crate) fn longer_of(monotonic: Option<Duration>, wall: Option<Duration>) -> Option<Duration> {
    let monotonic = monotonic?;
    Some(wall.map_or(monotonic, |wall| wall.max(monotonic)))
}

/// When a call's first try began, on both clocks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallStart {
    monotonic: Monotonic,
    wall: Wall,
}

#[cfg(not(target_arch = "wasm32"))]
type Monotonic = std::time::Instant;

#[cfg(not(target_arch = "wasm32"))]
type Wall = std::time::SystemTime;

/// Milliseconds on the browser's monotonic clock, if it has one.
#[cfg(target_arch = "wasm32")]
type Monotonic = Option<u64>;

/// Milliseconds on the browser's wall clock, if it gives a usable reading.
#[cfg(target_arch = "wasm32")]
type Wall = Option<u64>;

#[cfg(not(target_arch = "wasm32"))]
impl CallStart {
    /// Now, as the start of a call's first try.
    pub(crate) fn now() -> Self {
        Self { monotonic: std::time::Instant::now(), wall: std::time::SystemTime::now() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Elapsed for CallStart {
    fn elapsed(&self) -> Option<Duration> {
        // `duration_since` fails when the wall clock is now before the start: that adds nothing.
        let wall = std::time::SystemTime::now().duration_since(self.wall).ok();
        longer_of(Some(self.monotonic.elapsed()), wall)
    }
}

#[cfg(target_arch = "wasm32")]
impl CallStart {
    /// Now, as the start of a call's first try.
    pub(crate) fn now() -> Self {
        Self { monotonic: performance_millis(), wall: wall_millis() }
    }
}

#[cfg(target_arch = "wasm32")]
impl Elapsed for CallStart {
    fn elapsed(&self) -> Option<Duration> {
        let monotonic = self.monotonic.zip(performance_millis());
        let monotonic = monotonic.map(|(start, now)| now.saturating_sub(start));
        // `checked_sub` is `None` when the wall clock is now before the start: that adds nothing.
        let wall = self.wall.zip(wall_millis()).and_then(|(start, now)| now.checked_sub(start));
        longer_of(monotonic.map(Duration::from_millis), wall.map(Duration::from_millis))
    }
}

/// The browser's monotonic clock in whole milliseconds: `performance.now()`, or `None` on a host
/// without it.
#[cfg(target_arch = "wasm32")]
fn performance_millis() -> Option<u64> {
    performance_now().and_then(whole_millis)
}

/// The browser's wall clock in whole milliseconds since the epoch: `Date.now()`.
#[cfg(target_arch = "wasm32")]
fn wall_millis() -> Option<u64> {
    whole_millis(js_sys::Date::now())
}

/// A clock reading in whole milliseconds; `None` for one that is not a finite number.
#[cfg(target_arch = "wasm32")]
fn whole_millis(millis: f64) -> Option<u64> {
    // `as` saturates: a negative reading (none is expected) counts as 0.
    millis.is_finite().then_some(millis as u64)
}

/// `performance.now()` of the global scope (a window or a worker), if it has one.
#[cfg(target_arch = "wasm32")]
fn performance_now() -> Option<f64> {
    use wasm_bindgen::{JsCast, JsValue};

    let performance =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("performance")).ok()?;
    let now = js_sys::Reflect::get(&performance, &JsValue::from_str("now")).ok()?;
    let now: js_sys::Function = now.dyn_into().ok()?;
    now.call0(&performance).ok()?.as_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A monotonic clock's reading in the tests.
    const MONOTONIC: Duration = Duration::from_secs(60);

    #[test]
    fn a_wall_clock_behind_the_monotonic_one_changes_nothing() {
        let behind = MONOTONIC.saturating_sub(Duration::from_secs(1));
        assert_eq!(longer_of(Some(MONOTONIC), Some(behind)), Some(MONOTONIC));
    }

    #[test]
    fn a_wall_clock_ahead_counts_as_a_suspend_the_monotonic_one_missed() {
        let suspended = MONOTONIC.saturating_add(Duration::from_secs(3_600));
        assert_eq!(longer_of(Some(MONOTONIC), Some(suspended)), Some(suspended));
    }

    #[test]
    fn a_wall_clock_set_backwards_adds_nothing() {
        assert_eq!(longer_of(Some(MONOTONIC), None), Some(MONOTONIC));
        assert_eq!(longer_of(Some(Duration::ZERO), None), Some(Duration::ZERO));
    }

    #[test]
    fn without_a_monotonic_reading_the_time_is_not_measured() {
        assert_eq!(longer_of(None, Some(MONOTONIC)), None);
        assert_eq!(longer_of(None, None), None);
    }
}
