// SPDX-License-Identifier: AGPL-3.0-only
//! The change feed (#14): [`crate::Client::changes`] gives a [`ChangeFeed`] and the
//! [`FeedDriver`] that runs its WebSocket; each [`Subscription`] yields [`FeedEvent`]s. How it
//! works is in the crate's README.

mod auth;
mod command;
mod driver;
mod feed;
mod frame;
mod limits;
mod machine;
mod reconnect;
mod session_end;
mod slot;
mod subscription;
mod url;

#[cfg(not(target_arch = "wasm32"))]
mod native_socket;
#[cfg(target_arch = "wasm32")]
mod wasm_socket;

#[cfg(not(target_arch = "wasm32"))]
use native_socket as socket;
#[cfg(target_arch = "wasm32")]
use wasm_socket as socket;

pub use driver::FeedDriver;
pub use feed::{ChangeFeed, FeedEvent};
pub use subscription::Subscription;
