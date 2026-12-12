// SPDX-License-Identifier: AGPL-3.0-only
//! [`user_routes`]: the user administration routes, at the paths the route table gives the User
//! record type, mounted beside the record routes behind the same record gate (authentication,
//! the principal's limits and their write limit).

use axum::Router;
use axum::routing::{post, put};

use super::create::create;
use super::disable::post_disable;
use super::password::put_password;
use super::paths::UserPaths;
use crate::app::AppState;
use crate::records::RouteTable;

/// The three user routes; none when the schema has no User record type. `POST` on the users'
/// collection merges with the record routes' `GET` there, which `RouteTable::build` leaves as
/// the path's only other method.
pub(crate) fn user_routes(table: &RouteTable) -> Router<AppState> {
    let Some(paths) = UserPaths::of(table) else {
        return Router::new();
    };
    Router::new()
        .route(&paths.collection, post(create))
        .route(&paths.password, put(put_password))
        .route(&paths.disable, post(post_disable))
}
