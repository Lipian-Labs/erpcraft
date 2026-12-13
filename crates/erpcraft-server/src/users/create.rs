// SPDX-License-Identifier: AGPL-3.0-only
//! `POST /api/v1/users`: creates a user through erpcraft-auth's `create_user_on`, which checks
//! and normalises the email (trimmed, lower-cased: it is also the user's name), the full name,
//! the language and the time zone, and refuses an email another user of the tenant has. With a
//! `password`, sets it in the same transaction (`set_password_on`) and records it as a security
//! event, set by the creator for the new user (`password_reset`, as an administrator's reset;
//! `super::password`). Needs Create on the User record type. Answers `201 Created` with a
//! `Location` header and the user as
//! `GET /api/v1/users/{name}` reads them, never with the password or its hash. The user is read
//! back with no second permission check once Create has passed, so a caller with Create but not
//! Read still gets the user they made (as with the generic create, whose answer needs no Read).
//!
//! The idempotency hash covers the method, the path and the body's fields with the password
//! replaced by whether one was given: the hash is a fast, unsalted SHA-256 that the application
//! role can read back, so a password in it could be found by guessing. A retry with the same key
//! and the same fields but another password therefore replays the first answer, as for any
//! retry; a client makes a new key for a new change.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::StatusCode;
use axum::response::Response;
use erpcraft_api::{NewUserRequest, UserType};
use erpcraft_audit::SecurityEvent;
use erpcraft_auth::Principal;
use erpcraft_auth::password::Password;
use erpcraft_auth::user::{NewUser, PreparedPassword, UserType as StoredUserType};
use serde::Serialize;
use serde_json::Value;
use sqlx::{Postgres, Transaction};

use super::access::may_create;
use super::context::UserContext;
use super::password::record_password_event;
use super::stored::{audit_create, load_user};
use super::write::{Change, Plan, from_auth, respond};
use crate::app::AppState;
use crate::idempotency::{IdempotencyKey, REQUEST_HASH_BYTES, Reply, request_hash};
use crate::records::{RouteTarget, location};
use crate::respond::ServerError;

/// The text of a create's body that is not the JSON it takes.
const NOT_A_NEW_USER: &str = "The body must be a JSON object with email and full_name, and \
     optionally language, time_zone, user_type (Staff or Portal) and password.";

/// A create, checked and ready to run: the new user's fields, the password hashed, and the
/// users' collection for the `Location`.
pub(crate) struct NewUserPlan {
    /// The fields as sent, with the password taken out.
    fields: NewUserRequest,
    /// The first password, checked and hashed, if one was given.
    password: Option<PreparedPassword>,
    /// What the users' collection path serves, for the `Location` of the new user.
    target: Arc<RouteTarget>,
}

/// What a create's idempotency hash covers instead of its body: every field but the password,
/// and whether one was given.
#[derive(Serialize)]
struct Fingerprint<'a> {
    email: &'a str,
    full_name: &'a str,
    language: Option<&'a str>,
    time_zone: Option<&'a str>,
    user_type: UserType,
    has_password: bool,
}

/// `POST` on the users' collection.
pub(crate) async fn create(
    State(state): State<AppState>,
    context: UserContext,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let plan = prepare(&state, &context, body).await;
    respond(&state, &context, plan).await
}

/// Checks what can be checked before any transaction, and hashes the password.
async fn prepare(
    state: &AppState,
    context: &UserContext,
    body: Result<Bytes, BytesRejection>,
) -> Result<Plan, ServerError> {
    let key = IdempotencyKey::from_headers(&context.headers)?;
    let bytes = body.map_err(ServerError::BodyRejected)?;
    let mut fields: NewUserRequest = serde_json::from_slice(&bytes)
        .map_err(|source| ServerError::malformed(NOT_A_NEW_USER, source))?;
    let typed = fields.password.take();
    let hash = fingerprint_hash(context, (&fields, typed.is_some()))?;
    let target = state
        .routes()
        .get(&context.matched)
        .cloned()
        .ok_or(ServerError::Internal("the users' collection is not in the route table"))?;
    let password = match typed {
        Some(typed) => Some(
            state
                .auth()
                .prepare_password(Password::new(typed))
                .await
                .map_err(|error| from_auth(state, error))?,
        ),
        None => None,
    };
    let change = Change::Create(NewUserPlan { fields, password, target });
    Ok(Plan { key, hash, change })
}

/// The request hash of a create: the method, the path and the [`Fingerprint`] of its fields.
fn fingerprint_hash(
    context: &UserContext,
    (fields, has_password): (&NewUserRequest, bool),
) -> Result<[u8; REQUEST_HASH_BYTES], ServerError> {
    let fingerprint = Fingerprint {
        email: &fields.email,
        full_name: &fields.full_name,
        language: fields.language.as_deref(),
        time_zone: fields.time_zone.as_deref(),
        user_type: fields.user_type,
        has_password,
    };
    let bytes = serde_json::to_vec(&fingerprint).map_err(|source| ServerError::StoredJson {
        what: "a new user's fields could not be written as JSON",
        source,
    })?;
    Ok(request_hash(context.method.as_str(), &context.path, &bytes))
}

/// Creates the user of `plan`, as `principal`, in the write's transaction.
pub(crate) async fn create_user(
    state: &AppState,
    tx: &mut Transaction<'_, Postgres>,
    (principal, plan): (Principal, &NewUserPlan),
) -> Result<Reply, ServerError> {
    may_create(state, tx, principal).await?;
    let fields = &plan.fields;
    let new_user = NewUser {
        email: &fields.email,
        full_name: &fields.full_name,
        language: fields.language.as_deref(),
        time_zone: fields.time_zone.as_deref(),
        user_type: stored_user_type(fields.user_type),
    };
    let auth = state.auth();
    let tenant = principal.tenant_id;
    let id = auth.create_user_on(tx, (tenant, &new_user)).await;
    let id = id.map_err(|error| from_auth(state, error))?;
    if let Some(password) = &plan.password {
        let set = auth.set_password_on(tx, (tenant, id), password).await;
        set.map_err(|error| from_auth(state, error))?;
        let event = SecurityEvent::PasswordReset { user: id, by: principal.user_id };
        record_password_event(tx, tenant, event).await?;
    }
    let created = load_user(state, tx, (principal, id)).await?;
    audit_create(state, tx, (principal, &created)).await?;
    let location = location(&plan.target, &created);
    let data = Some(Value::Object(created.record));
    Ok(Reply { status: StatusCode::CREATED, data, location, etag: Some(created.version) })
}

/// erpcraft-auth's user type for the wire's.
fn stored_user_type(user_type: UserType) -> StoredUserType {
    match user_type {
        UserType::Staff => StoredUserType::Staff,
        UserType::Portal => StoredUserType::Portal,
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, Method};
    use erpcraft_auth::{TenantId, UserId};

    use super::*;
    use crate::edge::RequestId;

    fn context() -> UserContext {
        UserContext {
            request_id: RequestId::fresh(),
            principal: Principal { tenant_id: TenantId(1), user_id: UserId(1) },
            matched: "/api/v1/users".to_owned(),
            method: Method::POST,
            path: "/api/v1/users".to_owned(),
            headers: HeaderMap::new(),
        }
    }

    fn fields(body: &str) -> NewUserRequest {
        let mut fields: NewUserRequest = serde_json::from_str(body).unwrap();
        fields.password = None;
        fields
    }

    #[test]
    fn the_hash_covers_whether_a_password_was_given_but_never_the_password() {
        let body = r#"{"email":"ana@example.com","full_name":"Ana"}"#;
        let without = fingerprint_hash(&context(), (&fields(body), false)).unwrap();
        let with = fingerprint_hash(&context(), (&fields(body), true)).unwrap();
        assert_ne!(without, with);
        let covered = br#"{"email":"ana@example.com","full_name":"Ana","language":null,"time_zone":null,"user_type":"Staff","has_password":true}"#;
        assert_eq!(with, request_hash("POST", "/api/v1/users", covered));
    }

    #[test]
    fn another_field_is_another_request() {
        let ana = fields(r#"{"email":"ana@example.com","full_name":"Ana"}"#);
        let bea = fields(r#"{"email":"bea@example.com","full_name":"Ana"}"#);
        let ana = fingerprint_hash(&context(), (&ana, true)).unwrap();
        let bea = fingerprint_hash(&context(), (&bea, true)).unwrap();
        assert_ne!(ana, bea);
    }

    #[test]
    fn the_wire_user_types_are_the_stored_ones() {
        assert_eq!(stored_user_type(UserType::Staff), StoredUserType::Staff);
        assert_eq!(stored_user_type(UserType::Portal), StoredUserType::Portal);
    }
}
