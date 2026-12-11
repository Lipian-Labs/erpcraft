// SPDX-License-Identifier: AGPL-3.0-only
//! `GET /healthz` and `GET /readyz`.

mod handlers;

pub(crate) use handlers::health_routes;
