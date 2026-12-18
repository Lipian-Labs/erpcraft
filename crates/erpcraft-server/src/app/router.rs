// SPDX-License-Identifier: AGPL-3.0-only
//! [`app`]: the whole router.
//!
//! From the outside in: the CORS layer when the configuration lists browser origins (it answers
//! preflights itself and adds its headers to every other answer, envelopes the edge layer wrote
//! included); the edge layer (request id, timeout, envelope for everything, response
//! headers), the panic catcher, the body limit; then the routes: the record routes, the user
//! administration routes, the descriptions of record types, the two-factor routes and the
//! attachment routes (whose uploads take the configured largest upload as their body limit
//! instead) behind the record gate (authentication and rate limits), the sign-in routes and the
//! change feed's WebSocket behind the address gate (the feed authenticates with its first
//! message), the agents' endpoint behind a gate of its own when it is switched on, and the health
//! routes with no gate. A path no route has, and a method a path does not take, get Axum's bare
//! 404 and 405, which the edge layer turns into envelopes.

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn_with_state;
use tower_http::catch_panic::CatchPanicLayer;

use super::state::AppState;
use crate::attachments::attachment_routes;
use crate::auth::auth_routes;
use crate::changes::change_routes;
use crate::edge::{cors_layer, edge, panic_response};
use crate::health::health_routes;
use crate::mcp::mcp_routes;
use crate::meta::meta_routes;
use crate::rate_limit::{address_gate, record_gate};
use crate::records::record_routes;
use crate::two_factor::two_factor_routes;
use crate::users::user_routes;

/// The router of the whole API over `state`. Serve it with
/// `into_make_service_with_connect_info::<SocketAddr>()`: the gates read the client address
/// from the connection (and, when the peer is a trusted proxy, from `X-Forwarded-For`).
pub fn app(state: AppState) -> Router {
    let records = record_routes(state.routes())
        .merge(user_routes(state.routes()))
        .merge(attachment_routes(state.routes(), &state.config().files))
        .merge(meta_routes())
        .merge(two_factor_routes())
        .route_layer(from_fn_with_state(state.clone(), record_gate));
    let auth = auth_routes().route_layer(from_fn_with_state(state.clone(), address_gate));
    let changes = change_routes().route_layer(from_fn_with_state(state.clone(), address_gate));
    let agents = if state.config().mcp.enabled { mcp_routes(&state) } else { Router::new() };
    let router = Router::new()
        .merge(records)
        .merge(auth)
        .merge(changes)
        .merge(agents)
        .merge(health_routes())
        .layer(DefaultBodyLimit::max(state.config().body_limit))
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(from_fn_with_state(state.clone(), edge));
    let router = match cors_layer(&state.config().cors) {
        Some(cors) => router.layer(cors),
        None => router,
    };
    router.with_state(state)
}
