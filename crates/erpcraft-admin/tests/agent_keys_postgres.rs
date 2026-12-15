// SPDX-License-Identifier: AGPL-3.0-only
//! `agent-key create`, `agent-key list` and `agent-key revoke` against Postgres (#98): a key that
//! signs its user in and reads only unless writing was allowed, its security event in the same
//! transaction naming the key and the operator and nothing of the key's text, a revoked key
//! refused, and every refusal leaving nothing behind.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::sync::Arc;

use common::{OS_USER, PASSWORD, Piped, TestDb, as_operator, migrated_by_admin};
use erpcraft_admin::agent_key::{RevokedKey, create_agent_key, list_agent_keys, revoke_agent_key};
use erpcraft_admin::cli::{AgentKeyRef, DEFAULT_ROLE, NewAdminUser, NewAgentKeyRequest, UserRef};
use erpcraft_admin::operator::Admin;
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::user::{UserAccount, create_user, disable_user};
use erpcraft_admin::{AdminError, Exit};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::{AuthError, AuthService, TenantId, TokenRefusal};
use sqlx::postgres::PgPool;

const TENANT_NAME: &str = "Acme Ltd";
const EMAIL: &str = "ana@example.com";
const PROGRAM: &str = "erpcraft_admin";

/// An agent key's event: event, user, acting user, system actor, account, key.
type EventRow = (String, i64, Option<i64>, Option<String>, Option<String>, Option<i64>);

/// A migrated database with one tenant and one user, both made by the program.
struct Fixture {
    db: TestDb,
    admin: Admin,
    tenant: TenantId,
    user: UserAccount,
    auth: AuthService,
}

impl Fixture {
    async fn new() -> Self {
        let db = migrated_by_admin().await;
        let admin = as_operator(&db.pool);
        let tenant = create_tenant(&admin, TENANT_NAME).await.expect("create the tenant");
        let new = NewAdminUser {
            tenant: TENANT_NAME.to_owned(),
            email: EMAIL.to_owned(),
            full_name: "Ana Example".to_owned(),
            roles: vec![DEFAULT_ROLE.to_owned()],
        };
        let created = create_user(&admin, &new, &mut Piped::line(PASSWORD)).await;
        let user = created.expect("create the user");
        let auth = AuthService::new(db.pool.clone(), Arc::new(SystemClock)).expect("auth");
        Self { db, admin, tenant: TenantId(tenant.id), user, auth }
    }

    /// Drops the database; the operator's handle on the pool goes first.
    async fn finish(self) {
        drop(self.admin);
        self.db.drop_db().await;
    }
}

fn ana() -> UserRef {
    UserRef { tenant: TENANT_NAME.to_owned(), email: EMAIL.to_owned() }
}

fn request(may_write: bool) -> NewAgentKeyRequest {
    NewAgentKeyRequest { user: ana(), label: "Assistant".to_owned(), may_write }
}

fn key_ref(id: i64) -> AgentKeyRef {
    AgentKeyRef { tenant: TENANT_NAME.to_owned(), id }
}

/// The security events about agent keys.
async fn key_events(pool: &PgPool) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT event, user_id, actor_user_id, system_actor, os_user, agent_key_id \
           FROM security_events WHERE event LIKE 'agent\\_key\\_%' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the security events")
}

/// The event of the operator doing `event` to key `key` of user `user`.
fn by_operator(event: &str, (user, key): (i64, i64)) -> EventRow {
    let (program, os_user) = (Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()));
    (event.to_owned(), user, None, program, os_user, Some(key))
}

#[tokio::test]
async fn a_key_is_made_listed_and_revoked_each_change_with_its_event() {
    let f = Fixture::new().await;
    let reads = create_agent_key(&f.admin, &request(false)).await.expect("a read-only key");
    let writes = create_agent_key(&f.admin, &request(true)).await.expect("a writing key");
    for (made, may_write) in [(&reads, false), (&writes, true)] {
        let found = f.auth.authenticate_agent_key(f.tenant, made.key.expose()).await;
        let (principal, key) = found.expect("the key signs its user in");
        assert_eq!((principal.user_id.0, key.id.0), (f.user.id, made.id));
        assert_eq!(key.may_write, may_write);
        assert_eq!(made.user, f.user);
    }

    let revoked = revoke_agent_key(&f.admin, &key_ref(reads.id)).await.expect("revoke");
    let again = revoke_agent_key(&f.admin, &key_ref(reads.id)).await.expect("revoke again");
    let label = "Assistant".to_owned();
    assert_eq!(revoked, RevokedKey { label: label.clone(), changed: true });
    assert_eq!(again, RevokedKey { label, changed: false });
    let refused = f.auth.authenticate_agent_key(f.tenant, reads.key.expose()).await;
    assert!(matches!(refused, Err(AuthError::TokenRefused(TokenRefusal::Revoked))), "{refused:?}");
    assert!(f.auth.authenticate_agent_key(f.tenant, writes.key.expose()).await.is_ok());

    let listed = list_agent_keys(&f.admin, TENANT_NAME).await.expect("list");
    let shown: Vec<_> = listed
        .iter()
        .map(|key| (key.id.0, key.email.as_str(), key.may_write, key.revoked.is_some()))
        .collect();
    assert_eq!(shown, [(reads.id, EMAIL, false, true), (writes.id, EMAIL, true, false)]);

    // The second revocation changed nothing, so it left no event.
    let expected = [
        by_operator("agent_key_created", (f.user.id, reads.id)),
        by_operator("agent_key_created", (f.user.id, writes.id)),
        by_operator("agent_key_revoked", (f.user.id, reads.id)),
    ];
    assert_eq!(key_events(&f.db.pool).await, expected);
    let written: Vec<String> = sqlx::query_scalar(
        "SELECT s::text FROM security_events AS s UNION ALL SELECT a::text FROM audit_log AS a",
    )
    .fetch_all(&f.db.pool)
    .await
    .expect("read both tables as text");
    assert!(!written.join("\n").contains("kag_"), "a row holds a key");
    assert!(!format!("{reads:?}").contains("kag_"), "Debug shows the key");
    f.finish().await;
}

#[tokio::test]
async fn a_disabled_user_gets_no_key() {
    let f = Fixture::new().await;
    disable_user(&f.admin, &ana()).await.expect("disable");
    let refused = create_agent_key(&f.admin, &request(false)).await;
    let error = refused.expect_err("a disabled user's key would be refused");
    assert!(matches!(error, AdminError::UserDisabled { .. }), "{error:?}");
    let text = error.to_string();
    assert!(text.contains(EMAIL) && text.contains("is disabled"), "{text}");
    assert_eq!(error.exit(), Exit::Failure);
    assert_eq!(f.db.count("agent_keys").await, 0);
    assert!(key_events(&f.db.pool).await.is_empty());
    f.finish().await;
}

#[tokio::test]
async fn what_does_not_exist_is_refused_by_name_with_nothing_written() {
    let f = Fixture::new().await;
    let nobody = UserRef { email: "nobody@example.com".to_owned(), ..ana() };
    let no_user =
        create_agent_key(&f.admin, &NewAgentKeyRequest { user: nobody, ..request(false) }).await;
    assert!(matches!(no_user, Err(AdminError::UnknownUser { .. })), "{no_user:?}");
    let blank = NewAgentKeyRequest { label: "  ".to_owned(), ..request(false) };
    let no_label = create_agent_key(&f.admin, &blank).await;
    assert!(
        matches!(no_label, Err(AdminError::Auth(AuthError::InvalidAgentKeyLabel))),
        "{no_label:?}"
    );
    let no_key = revoke_agent_key(&f.admin, &key_ref(99)).await.expect_err("no such key");
    assert_eq!(
        no_key.to_string(),
        "the tenant \"Acme Ltd\" has no agent key with the id 99; nothing changed"
    );
    let no_tenant = list_agent_keys(&f.admin, "Nobody Ltd").await;
    assert!(matches!(no_tenant, Err(AdminError::UnknownTenant(_))), "{no_tenant:?}");
    assert_eq!(f.db.count("agent_keys").await, 0);
    assert!(key_events(&f.db.pool).await.is_empty());
    f.finish().await;
}

#[tokio::test]
async fn a_key_whose_event_cannot_be_written_is_not_made() {
    let f = Fixture::new().await;
    sqlx::raw_sql(
        "ALTER TABLE security_events ADD CONSTRAINT refuse_keys CHECK (agent_key_id IS NULL)",
    )
    .execute(&f.db.pool)
    .await
    .expect("make the event fail");
    let refused = create_agent_key(&f.admin, &request(false)).await;
    assert!(matches!(refused, Err(AdminError::Audit(_))), "{refused:?}");
    assert_eq!(f.db.count("agent_keys").await, 0);
    f.finish().await;
}
