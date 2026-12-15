// SPDX-License-Identifier: AGPL-3.0-only
//! Agents (#98): an MCP (Model Context Protocol) server at `/mcp`, over streamable HTTP, when
//! `ERPCRAFT_MCP=on`. Off, the path is an ordinary 404.
//!
//! It has no rules of its own. Each of its nine tools (`tools.rs`) makes one request (`call.rs`,
//! `target.rs`) to the record and meta routes, run in-process on an inner router (`mount.rs`), so
//! permissions, versions, idempotency, the audit log and the texts of refusals are the API's own;
//! the envelope that comes back becomes the tool's result (`answer.rs`).
//!
//! An agent signs in as any API client does, a bearer key and the tenant header, but only with an
//! agent key, which no other route accepts. The outer gate (`gate.rs`) authenticates and counts
//! the request against the key's user; the inner one refuses a write by a key that may only read
//! and counts a write. No tool takes or returns a credential, and the routes that take a password
//! are not on the inner router.
//!
//! The server keeps no MCP session: every request carries all it needs, so any server may answer
//! any request (`docs/plan.md`, "Deployment and high availability").

mod answer;
mod arguments;
mod call;
mod gate;
mod mount;
mod retry;
mod server;
mod target;
mod tools;

pub(crate) use mount::mcp_routes;
