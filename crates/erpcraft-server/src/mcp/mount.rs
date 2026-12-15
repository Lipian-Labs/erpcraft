// SPDX-License-Identifier: AGPL-3.0-only
//! Mounting `/mcp`: the MCP library's HTTP service behind the outer gate, over an inner router
//! that holds the record and meta routes behind the inner gate.

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn_with_state;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use tower_http::catch_panic::CatchPanicLayer;

use super::gate::{agent_gate, mcp_gate};
use super::server::AgentServer;
use crate::app::AppState;
use crate::edge::panic_response;
use crate::meta::meta_routes;
use crate::records::record_routes;

/// Where agents connect.
const MCP_PATH: &str = "/mcp";

/// The agents' endpoint over `state`, to merge into the app's router.
pub(crate) fn mcp_routes(state: &AppState) -> Router<AppState> {
    let server = AgentServer::new(state.clone(), inner_router(state));
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        http_config(state.config().body_limit),
    );
    Router::new()
        .route_service(MCP_PATH, service)
        .route_layer(from_fn_with_state(state.clone(), mcp_gate))
}

/// The routes the tools call in-process: the record and meta routes of the API, the same
/// handlers, behind the gate that takes the agent from the request's extensions. The user routes
/// (which take passwords) and the attachment routes are not among them, so no tool call can
/// reach one.
fn inner_router(state: &AppState) -> Router {
    record_routes(state.routes())
        .merge(meta_routes())
        .route_layer(from_fn_with_state(state.clone(), agent_gate))
        .layer(DefaultBodyLimit::max(state.config().body_limit))
        .layer(CatchPanicLayer::custom(panic_response))
        .with_state(state.clone())
}

/// How the library speaks HTTP: no sessions (any server may answer any request), plain JSON
/// answers, and bodies up to `body_limit`, as everywhere in the API.
///
/// The library takes only loopback `Host`s by default, against DNS rebinding: a web page that
/// makes a browser talk to a server it should not reach. That would refuse every deployed
/// server's own name, and it guards an endpoint that trusts whoever can connect. Here every
/// request needs a bearer key, which no browser holds or sends by itself, so the host check is
/// off. As no browser has business here at all, any request with an `Origin`, which every
/// cross-site `POST` of a browser carries, is refused.
fn http_config(body_limit: usize) -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(body_limit)
        .disable_allowed_hosts()
        .enforce_origin_validation()
}
