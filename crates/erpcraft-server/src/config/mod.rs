// SPDX-License-Identifier: AGPL-3.0-only
//! The server's knobs: [`Config`] for the app (timeouts, limits, retries), [`PoolSettings`] for
//! the database pool, and [`Settings`], everything the binary reads from the environment.
//! Every default is a named constant here, so tests override fields instead of editing code.

mod cleanup;
mod cors;
mod env;
mod feed;
mod files;
mod limits;
mod mcp;
mod proxies;
mod settings;
mod sign_in;

pub use cleanup::CleanupConfig;
pub use cors::{CorsConfig, InvalidOrigin};
pub use env::{DEFAULT_LISTEN, Settings, SettingsError};
pub use feed::FeedConfig;
pub use files::{ContentStoreConfig, DEFAULT_S3_REGION, FilesConfig, S3StoreConfig};
pub use limits::{RateLimits, RetryPolicy};
pub use mcp::McpConfig;
pub use proxies::{InvalidRange, IpRange, TrustedProxies};
pub use settings::{Config, PoolSettings};
pub use sign_in::SignInConfig;
