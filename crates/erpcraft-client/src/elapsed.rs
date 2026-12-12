// SPDX-License-Identifier: AGPL-3.0-only
//! How long the tries of one call have taken, for the retry deadline
//! ([`crate::RetryPolicy::max_elapsed`]). The transport asks an [`Elapsed`] before each retry, so
//! its tests give it a fixed answer instead of a clock.
//!
//! Natively the time is `std::time::Instant`'s, which is monotonic. `Instant::now` panics in a
//! browser (`wasm32-unknown-unknown` has no clock of its own), so there it is the page's or the
//! worker's `performance.now()`, monotonic too, read through `js-sys` (already a dependency for
//! the change feed) rather than a crate added for it; if a host has no `performance`, `Date.now()`
//! stands in, which a change of the system clock can move: backwards counts as no time passing,
//! forwards ends the retries early, never late.

use std::time::Duration;

/// How long the tries of one call have taken since the first began.
pub(crate) trait Elapsed {
    /// The time since the call's first try began.
    fn elapsed(&self) -> Duration;
}

/// When a call's first try began, on the platform's monotonic clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallStart(Start);

#[cfg(not(target_arch = "wasm32"))]
type Start = std::time::Instant;

/// Milliseconds on the browser's clock.
#[cfg(target_arch = "wasm32")]
type Start = u64;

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
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
}

#[cfg(target_arch = "wasm32")]
fn now() -> Start {
    browser_millis()
}

#[cfg(target_arch = "wasm32")]
impl Elapsed for CallStart {
    fn elapsed(&self) -> Duration {
        Duration::from_millis(browser_millis().saturating_sub(self.0))
    }
}

/// The browser's monotonic clock in whole milliseconds: `performance.now()`, or `Date.now()` on a
/// host without it. A value that is not a number reads as 0 (`as` saturates, NaN to 0).
#[cfg(target_arch = "wasm32")]
fn browser_millis() -> u64 {
    let millis = performance_now().unwrap_or_else(js_sys::Date::now);
    millis as u64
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
