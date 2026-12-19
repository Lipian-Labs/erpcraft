// SPDX-License-Identifier: AGPL-3.0-only
//! [`user_routes`]: the user administration routes and a user's activity, at the paths the route
//! table gives the User record type, mounted beside the record routes behind the same record gate
//! (authentication, the principal's limits and their write limit).

use axum::Router;
use axum::routing::{get, post, put};

use super::activity::{get_activity, get_activity_by_id};
use super::create::create;
use super::disable::post_disable;
use super::password::put_password;
use super::paths::UserPaths;
use crate::app::AppState;
use crate::records::RouteTable;

/// The user routes (create, password, disable, and a user's activity by name and by id); none
/// when the schema has no User record type. `POST` on the users' collection merges with the
/// record routes' `GET` there, which `RouteTable::build` leaves as the path's only other method.
pub(crate) fn user_routes(table: &RouteTable) -> Router<AppState> {
    let Some(paths) = UserPaths::of(table) else {
        return Router::new();
    };
    let routes = Router::new()
        .route(&paths.collection, post(create))
        .route(&paths.password, put(put_password))
        .route(&paths.disable, post(post_disable))
        .route(&paths.activity, get(get_activity));
    match &paths.id_activity {
        Some(by_id) => routes.route(by_id, get(get_activity_by_id)),
        None => routes,
    }
}
