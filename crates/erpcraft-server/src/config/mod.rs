// SPDX-License-Identifier: AGPL-3.0-only
//! The server's knobs: [`Config`] for the app (timeouts, limits, retries), [`PoolSettings`] for
//! the database pool, and [`Settings`], everything the binary reads from the environment.
//! Every default is a named constant here, so tests override fields instead of editing code.

mod cleanup;
mod env;
mod feed;
mod limits;
mod proxies;
mod settings;

pub use cleanup::CleanupConfig;
pub use env::{DEFAULT_LISTEN, Settings, SettingsError};
pub use feed::FeedConfig;
pub use limits::{RateLimits, RetryPolicy};
pub use proxies::{InvalidRange, IpRange, TrustedProxies};
pub use settings::{Config, PoolSettings};
