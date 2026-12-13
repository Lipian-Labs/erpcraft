// SPDX-License-Identifier: AGPL-3.0-only
//! The descriptions of record types the UI draws its generic list and form screens from:
//! `GET /api/v1/meta/record-types` and `GET /api/v1/meta/record-types/{name}`, behind the record
//! gate, with the caller's rights on each record type.

mod describe;
mod routes;
mod views;

pub(crate) use routes::meta_routes;
