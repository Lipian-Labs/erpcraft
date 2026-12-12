// SPDX-License-Identifier: AGPL-3.0-only
//! How long the tries of one call have taken, for the retry deadline
//! ([`crate::RetryPolicy::max_elapsed`]). The transport asks an [`Elapsed`] before each wait and
//! again after it, so its tests give it set answers instead of a clock.
//!
//! Natively the time is `std::time::Instant`'s, which is monotonic. `Instant::now` panics in a
//! browser (`wasm32-unknown-unknown` has no clock of its own), so there it is the page's or the
//! worker's `performance.now()`, monotonic too, read through `js-sys` (already a dependency for
//! the change feed) rather than a crate added for it. A host without `performance.now()` has no
//! monotonic clock, and the wall clock (`Date.now()`) is not used instead, since a change of the
//! system time moves it either way: the time then cannot be measured (`None`), and the transport
//! sends the first try only and returns its outcome, never retrying automatically.

use std::time::Duration;

/// How long the tries of one call have taken since the first began.
pub(crate) trait Elapsed {
    /// The time since the call's first try began, or `None` if it cannot be measured.
    fn elapsed(&self) -> Option<Duration>;
}

/// When a call's first try began, on the platform's monotonic clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallStart(Start);

#[cfg(not(target_arch = "wasm32"))]
type Start = std::time::Instant;

/// Milliseconds on the browser's monotonic clock, if it has one.
#[cfg(target_arch = "wasm32")]
type Start = Option<u64>;

impl CallStart {
    /// Now, as the start of a call's first try.
    pub(crate) fn now() -> Self {
        Self(now())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn now() -> Start {
    std::time::Instant::now()
}

#[cfg(not(target_arch = "wasm32"))]
impl Elapsed for CallStart {
    fn elapsed(&self) -> Option<Duration> {
        Some(self.0.elapsed())
    }
}

#[cfg(target_arch = "wasm32")]
fn now() -> Start {
    browser_millis()
}

#[cfg(target_arch = "wasm32")]
impl Elapsed for CallStart {
    fn elapsed(&self) -> Option<Duration> {
        let since = browser_millis()?.saturating_sub(self.0?);
        Some(Duration::from_millis(since))
    }
}

/// The browser's monotonic clock in whole milliseconds: `performance.now()`, or `None` on a host
/// without it. A value that is not a finite number is no reading either.
#[cfg(target_arch = "wasm32")]
fn browser_millis() -> Option<u64> {
    let millis = performance_now().filter(|millis| millis.is_finite())?;
    // `as` saturates: a negative reading (none is expected) counts as 0.
    Some(millis as u64)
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
