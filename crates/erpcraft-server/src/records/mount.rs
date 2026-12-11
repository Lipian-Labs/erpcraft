// SPDX-License-Identifier: AGPL-3.0-only
//! Mounting the route table: one `MethodRouter` per path, one generic handler per operation.

use axum::Router;
use axum::routing::MethodRouter;
use erpcraft_meta::Operation;

use super::read::{list, read};
use super::table::{RouteTable, RouteTarget};
use super::write::{create, delete, replace, update};
use crate::app::AppState;

/// Every record route of `table`, each path with the handlers of its operations.
pub(crate) fn record_routes(table: &RouteTable) -> Router<AppState> {
    table
        .iter()
        .fold(Router::new(), |router, (path, target)| router.route(path, method_router(target)))
}

/// The handlers of the operations `target` serves. `RouteTable::build` refused two routes of
/// one path with one method, so no method is set twice here.
fn method_router(target: &RouteTarget) -> MethodRouter<AppState> {
    target.operations().fold(MethodRouter::new(), |router, operation| match operation {
        Operation::List => router.get(list),
        Operation::Read => router.get(read),
        Operation::Create => router.post(create),
        Operation::Replace => router.put(replace),
        Operation::Update => router.patch(update),
        Operation::Delete => router.delete(delete),
    })
}
