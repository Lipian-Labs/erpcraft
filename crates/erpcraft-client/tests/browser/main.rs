// SPDX-License-Identifier: AGPL-3.0-only
//! erpcraft-client in a browser (#48): `wasm-bindgen-test` runs these tests in headless Chrome
//! and Firefox, on a page served from `http://127.0.0.1:8000`, against a running
//! `erpcraft-server` on another origin that lists that page's origin in `ERPCRAFT_CORS_ORIGINS`,
//! and against the browser test's fixture (`scripts/browser-test-fixture.py`), which answers what
//! the server cannot be made to answer: a `503` once, a body without its length, and redirects to
//! another origin.
//!
//! The addresses, the tenant and the user are read when the tests are built (`option_env!`, the
//! only environment a test in a browser has), from variables the CI step sets after making the
//! tenant and user with `erpcraft-admin` (`settings.rs`). Built for any other target this crate
//! is empty.
//!
//! - `session.rs`: sign-in, refresh and sign-out through `fetch`, the bearer token across
//!   origins, and a token refused after sign-out.
//! - `records.rs`: create, read with the version from `ETag`, list, delete with `If-Match`; a
//!   write sent again under its key replayed (`idempotency-replayed` read across origins); the
//!   body limit on an answer that announces its length.
//! - `transport.rs`: the wait before a retry on the browser's timers and the server's
//!   `Retry-After` read across origins, the key sent again on the retry, and the body limit on an
//!   answer read whole first.
//! - `redirect.rs`: what `fetch` does with `Authorization` on a redirect to another origin.

// Two attributes, not `all(..)`: clippy.toml's test allowances look for a plain `cfg(test)`.
#![cfg(test)]
#![cfg(target_arch = "wasm32")]

mod records;
mod redirect;
mod session;
mod settings;
mod transport;

wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);
