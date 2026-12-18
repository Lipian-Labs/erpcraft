// SPDX-License-Identifier: AGPL-3.0-only
//! `two-factor-sign-in require` against Postgres (#23): the rule set and shown, each change with
//! its security event in the same transaction, naming the operator and no user; a change that
//! changes nothing leaving none; an unknown tenant refused; one tenant's rule leaving another's
//! alone; and a System Manager's session held to `administrators` from the moment it is set.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use common::{OS_USER, PASSWORD, Piped, TestDb, as_operator, migrated_by_admin};
use erpcraft_admin::cli::{DEFAULT_ROLE, NewAdminUser};
use erpcraft_admin::operator::Admin;
use erpcraft_admin::sign_in::{set_two_factor_rule, show_two_factor_rule};
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::user::create_user;
use erpcraft_admin::{AdminError, Exit};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::password::Password;
use erpcraft_auth::{AuthService, SecondFactor, SignIn, TenantId, TwoFactorRule};
use sqlx::postgres::PgPool;

const ACME: &str = "Acme Ltd";
const OTHER: &str = "Other Ltd";
const ANA: &str = "ana@example.com";
const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A security event: tenant, event, user, system actor, account, issuer.
type EventRow = (i64, String, Option<i64>, Option<String>, Option<String>, Option<String>);

/// A migrated database with two tenants made by the program.
struct Fixture {
    db: TestDb,
    admin: Admin,
    acme: TenantId,
    other: TenantId,
}

impl Fixture {
    async fn new() -> Self {
        let db = migrated_by_admin().await;
        let admin = as_operator(&db.pool);
        let acme = TenantId(create_tenant(&admin, ACME).await.expect("create Acme").id);
        let other = TenantId(create_tenant(&admin, OTHER).await.expect("create Other").id);
        Self { db, admin, acme, other }
    }

    /// Drops the database; the operator's handle on the pool goes first.
    async fn finish(self) {
        drop(self.admin);
        self.db.drop_db().await;
    }
}

/// The security events but those of passwords set.
async fn events(pool: &PgPool) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT tenant_id, event, user_id, system_actor, os_user, provider_issuer \
           FROM security_events WHERE event <> 'password_reset' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the security events")
}

/// The operator's event `event` about the whole tenant `tenant`.
fn by_operator(tenant: TenantId, event: &str) -> EventRow {
    let (program, os_user) = (Some("erpcraft_admin".to_owned()), Some(OS_USER.to_owned()));
    (tenant.0, event.to_owned(), None, program, os_user, None)
}

#[tokio::test]
async fn the_rule_is_set_and_shown_each_change_with_its_event_and_a_repeat_with_none() {
    let f = Fixture::new().await;
    let at_first = show_two_factor_rule(&f.admin, ACME).await.unwrap();
    let everyone = set_two_factor_rule(&f.admin, (ACME, TwoFactorRule::Everyone)).await.unwrap();
    let again = set_two_factor_rule(&f.admin, (ACME, TwoFactorRule::Everyone)).await.unwrap();
    let shown = show_two_factor_rule(&f.admin, ACME).await.unwrap();
    let admins = set_two_factor_rule(&f.admin, (ACME, TwoFactorRule::Administrators)).await;
    let nobody = set_two_factor_rule(&f.admin, (ACME, TwoFactorRule::Nobody)).await;
    let rows = events(&f.db.pool).await;
    let acme = f.acme;
    f.finish().await;

    assert_eq!(at_first, TwoFactorRule::Nobody);
    assert!(everyone);
    assert!(!again, "already so: nothing changed");
    assert_eq!(shown, TwoFactorRule::Everyone);
    assert!(admins.unwrap() && nobody.unwrap());
    let expected = [
        by_operator(acme, "two_factor_required_everyone"),
        by_operator(acme, "two_factor_required_admins"),
        by_operator(acme, "two_factor_required_nobody"),
    ];
    assert_eq!(rows, expected);
}

#[tokio::test]
async fn an_unknown_tenant_is_refused_and_changes_nothing() {
    let f = Fixture::new().await;
    let set = set_two_factor_rule(&f.admin, ("Nobody Ltd", TwoFactorRule::Everyone)).await;
    let shown = show_two_factor_rule(&f.admin, "Nobody Ltd").await;
    let rows = events(&f.db.pool).await;
    f.finish().await;

    let error = set.unwrap_err();
    assert!(matches!(error, AdminError::UnknownTenant(ref name) if name == "Nobody Ltd"));
    assert_eq!(error.exit(), Exit::Failure);
    assert!(matches!(shown, Err(AdminError::UnknownTenant(_))), "{shown:?}");
    assert!(rows.is_empty());
}

#[tokio::test]
async fn one_tenants_rule_leaves_another_tenants_alone() {
    let f = Fixture::new().await;
    set_two_factor_rule(&f.admin, (OTHER, TwoFactorRule::Everyone)).await.unwrap();
    let ours = show_two_factor_rule(&f.admin, ACME).await.unwrap();
    let theirs = show_two_factor_rule(&f.admin, OTHER).await.unwrap();
    let rows = events(&f.db.pool).await;
    let other = f.other;
    f.finish().await;

    assert_eq!(ours, TwoFactorRule::Nobody);
    assert_eq!(theirs, TwoFactorRule::Everyone);
    assert_eq!(rows, [by_operator(other, "two_factor_required_everyone")]);
}

#[tokio::test]
async fn a_system_managers_open_session_is_held_once_administrators_is_set() {
    let f = Fixture::new().await;
    let new = NewAdminUser {
        tenant: ACME.to_owned(),
        email: ANA.to_owned(),
        full_name: "Ana".to_owned(),
        roles: vec![DEFAULT_ROLE.to_owned()],
    };
    create_user(&f.admin, &new, &mut Piped::line(PASSWORD)).await.expect("create Ana");
    let auth = AuthService::new(f.db.pool.clone(), Arc::new(SystemClock)).expect("auth");
    let sign_in = SignIn {
        email: ANA,
        password: Password::new(PASSWORD.to_owned()),
        client_address: ADDRESS,
        second_factor: SecondFactor { code: None, key: None },
    };
    let session = auth.sign_in(f.acme, sign_in).await.expect("sign Ana in");
    let token = session.access_token.expose();
    let before = auth.authenticate_session(f.acme, token).await.unwrap();
    set_two_factor_rule(&f.admin, (ACME, TwoFactorRule::Administrators)).await.unwrap();
    let after = auth.authenticate_session(f.acme, token).await.unwrap();
    f.finish().await;

    assert!(!before.must_set_up_second_factor);
    assert!(after.must_set_up_second_factor, "the rule holds for a session already open");
}
