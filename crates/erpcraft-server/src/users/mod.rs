// SPDX-License-Identifier: AGPL-3.0-only
//! User administration (#45): creating users, setting their passwords and disabling them,
//! through erpcraft-auth, which checks the email and the password and signs a disabled user out
//! everywhere. The record store refuses the generic create, replace and update of users for that
//! reason; reading, listing and deleting users stay with the record routes.
//!
//! - `POST /api/v1/users` creates (`create.rs`), `PUT /api/v1/users/{name}/password` sets a
//!   password, one's own only with the current one (`password.rs`),
//!   `POST /api/v1/users/{name}/disable` disables (`disable.rs`). The paths are the ones the
//!   route table gives the User record type (`paths.rs`).
//! - Disabling is an action, not a field write: erpcraft-auth offers no general profile update
//!   yet, and the server never writes user rows itself, so `PATCH /api/v1/users/{name}` waits
//!   for one.
//! - Every route is a write, run as the record writes are (`write.rs`): an idempotency key, one
//!   `SERIALIZABLE` transaction holding the claim, the permission check (`access.rs`),
//!   erpcraft-auth's `_on` methods with the same transaction, the read-back (no second permission
//!   check: the route's own has passed) and the audit row (`stored.rs`), retried on a
//!   serialization failure, replayed on a retry.
//! - Setting a password and disabling stop a sign-in in progress too: erpcraft-auth's sign-in
//!   re-checks the user under a row lock that conflicts with both writes (a write that waited
//!   for a sign-in fails with a serialization failure and runs again, revoking its session).
//! - `GET /api/v1/users/{name}/activity` and `GET /api/v1/users/by-id/{id}/activity` read what
//!   a user did (`activity.rs`): their own, or another's with read on that user's record; only
//!   the rows of records the caller may read now. Read-only, so outside the write path above.
//! - No password reaches the idempotency table, the audit log or a log line: it is hashed with
//!   argon2id before the transaction, request hashes leave it out, and the stored responses are
//!   the user as read and empty `204`s.

mod access;
mod activity;
mod context;
mod create;
mod disable;
mod password;
mod paths;
mod routes;
mod stored;
mod write;

pub(crate) use paths::is_replaced;
pub(crate) use routes::user_routes;
