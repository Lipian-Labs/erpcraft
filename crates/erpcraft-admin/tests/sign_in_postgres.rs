// SPDX-License-Identifier: AGPL-3.0-only
//! `sign-in-provider`, `password-sign-in`, `local-admin` and `sign-in-link` against Postgres
//! (#102): each change with its security event in the same transaction, naming the operator; a
//! change that changes nothing leaving none; the last local administrator kept on every path the
//! program has, two removals at once included; and a user linked by their own sign-in while
//! linking is open, then unlinked.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use common::{OS_USER, PASSWORD, Piped, TestDb, as_operator, migrated_by_admin};
use erpcraft_admin::AdminError;
use erpcraft_admin::cli::{DEFAULT_ROLE, NewAdminUser, OpenLinkRequest, ProviderRequest, UserRef};
use erpcraft_admin::operator::Admin;
use erpcraft_admin::sign_in::{
    add_local_admin, list_local_admins, open_links, remove_link, remove_local_admin,
    remove_provider, set_password_sign_in, set_provider, show_provider,
};
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::user::{create_user, disable_user};
use erpcraft_auth::clock::SystemClock;
use erpcraft_auth::{
    AuthError, AuthService, BeginProviderSignIn, FinishProvider, ProviderChange,
    ProviderFieldError, ProviderIdentity, SessionTokens, TenantId, TokenRefusal,
};
use sqlx::postgres::PgPool;

const TENANT_NAME: &str = "Acme Ltd";
const ANA: &str = "ana@example.com";
const BEN: &str = "ben@example.com";
const ISSUER: &str = "https://id.example";
const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
/// The client's verifier and state: 43 characters of base64url.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// A sign-in event: event, user, system actor, account, issuer.
type EventRow = (String, Option<i64>, Option<String>, Option<String>, Option<String>);

/// A migrated database with one tenant and two System Managers, all made by the program.
struct Fixture {
    db: TestDb,
    admin: Admin,
    tenant: TenantId,
    ana: i64,
    ben: i64,
    auth: AuthService,
}

impl Fixture {
    async fn new() -> Self {
        let db = migrated_by_admin().await;
        let admin = as_operator(&db.pool);
        let tenant = create_tenant(&admin, TENANT_NAME).await.expect("create the tenant");
        let ana = add_user(&admin, ANA).await;
        let ben = add_user(&admin, BEN).await;
        let auth = AuthService::new(db.pool.clone(), Arc::new(SystemClock)).expect("auth");
        Self { db, admin, tenant: TenantId(tenant.id), ana, ben, auth }
    }

    /// Drops the database; the operator's handle on the pool goes first.
    async fn finish(self) {
        drop(self.admin);
        self.db.drop_db().await;
    }

    /// A provider set, both users local administrators, and passwords off for everybody else.
    async fn without_passwords(&self) {
        set_provider(&self.admin, &provider(ISSUER)).await.expect("set the provider");
        add_local_admin(&self.admin, &user(ANA)).await.expect("add Ana");
        add_local_admin(&self.admin, &user(BEN)).await.expect("add Ben");
        let off = set_password_sign_in(&self.admin, (TENANT_NAME, false)).await;
        assert!(off.expect("turn passwords off"));
    }

    /// Signs the account `subject` in through the provider, as the server would.
    async fn sign_in_through_provider(
        &self,
        (subject, email): (&str, &str),
    ) -> Result<SessionTokens, AuthError> {
        let begin = BeginProviderSignIn {
            issuer: ISSUER,
            client_challenge: &erpcraft_api::code_challenge(VERIFIER),
            client_state: VERIFIER,
            return_port: 49_152,
        };
        let started = self.auth.begin_provider_sign_in(self.tenant, begin).await?;
        let pending = self.auth.take_provider_sign_in(&started.state).await?;
        let identity = ProviderIdentity {
            issuer: ISSUER.to_owned(),
            subject: subject.to_owned(),
            verified_email: Some(email.to_owned()),
        };
        let code = self.auth.accept_provider_identity(&pending, &identity).await?;
        let finish = FinishProvider {
            code: code.expose(),
            code_verifier: VERIFIER,
            client_address: ADDRESS,
        };
        self.auth.finish_provider_sign_in(self.tenant, finish).await
    }
}

async fn add_user(admin: &Admin, email: &str) -> i64 {
    let new = NewAdminUser {
        tenant: TENANT_NAME.to_owned(),
        email: email.to_owned(),
        full_name: "A User".to_owned(),
        roles: vec![DEFAULT_ROLE.to_owned()],
    };
    create_user(admin, &new, &mut Piped::line(PASSWORD)).await.expect("create the user").id
}

fn user(email: &str) -> UserRef {
    UserRef { tenant: TENANT_NAME.to_owned(), email: email.to_owned() }
}

fn provider(issuer: &str) -> ProviderRequest {
    ProviderRequest {
        tenant: TENANT_NAME.to_owned(),
        issuer: issuer.to_owned(),
        client_id: "erpcraft".to_owned(),
        secret_name: "acme".to_owned(),
        label: None,
    }
}

/// The security events but those of passwords set.
async fn events(pool: &PgPool) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT event, user_id, system_actor, os_user, provider_issuer \
           FROM security_events WHERE event <> 'password_reset' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the security events")
}

/// The operator's event `event`, about a user or an issuer.
fn by_operator(event: &str, (user, issuer): (Option<i64>, Option<&str>)) -> EventRow {
    let (program, os_user) = (Some("erpcraft_admin".to_owned()), Some(OS_USER.to_owned()));
    (event.to_owned(), user, program, os_user, issuer.map(str::to_owned))
}

fn is_last_local_admin<T: std::fmt::Debug>(result: &Result<T, AdminError>) -> bool {
    matches!(result, Err(AdminError::Auth(AuthError::LastLocalAdministrator)))
}

#[tokio::test]
async fn a_provider_is_set_shown_changed_and_removed_each_change_with_its_event() {
    let f = Fixture::new().await;
    assert_eq!(show_provider(&f.admin, TENANT_NAME).await.unwrap(), None);
    let set = set_provider(&f.admin, &provider(ISSUER)).await.unwrap();
    assert_eq!((set.change, set.settings.label.as_str()), (ProviderChange::Set, "id.example"));
    let again = set_provider(&f.admin, &provider(ISSUER)).await.unwrap();
    assert_eq!(again.change, ProviderChange::Unchanged);
    let renamed = ProviderRequest { label: Some("Acme".to_owned()), ..provider(ISSUER) };
    let changed = set_provider(&f.admin, &renamed).await.unwrap();
    assert_eq!(
        (changed.change, changed.settings.label.as_str()),
        (ProviderChange::Changed, "Acme")
    );
    assert_eq!(show_provider(&f.admin, TENANT_NAME).await.unwrap(), Some(changed.settings));
    let removed = remove_provider(&f.admin, TENANT_NAME).await.unwrap();
    assert_eq!((removed.issuer.as_str(), removed.unlinked.len()), (ISSUER, 0));
    let gone = remove_provider(&f.admin, TENANT_NAME).await;
    assert!(matches!(gone, Err(AdminError::Auth(AuthError::NoSignInProvider))), "{gone:?}");

    let about = (None, Some(ISSUER));
    let expected = [
        by_operator("provider_set", about),
        by_operator("provider_changed", about),
        by_operator("provider_removed", about),
    ];
    assert_eq!(events(&f.db.pool).await, expected);
    f.finish().await;
}

#[tokio::test]
async fn an_issuer_shared_by_every_organisation_is_refused() {
    let f = Fixture::new().await;
    let shared = provider("https://login.microsoftonline.com/common/v2.0");
    let refused = set_provider(&f.admin, &shared).await;
    let expected = AuthError::InvalidProvider(ProviderFieldError::SharedIssuer).to_string();
    assert_eq!(refused.unwrap_err().to_string(), expected);
    assert_eq!(show_provider(&f.admin, TENANT_NAME).await.unwrap(), None);
    assert!(events(&f.db.pool).await.is_empty());
    f.finish().await;
}

#[tokio::test]
async fn passwords_are_turned_off_only_with_a_provider_and_a_local_administrator() {
    let f = Fixture::new().await;
    let none = set_password_sign_in(&f.admin, (TENANT_NAME, false)).await;
    assert!(matches!(none, Err(AdminError::Auth(AuthError::NoSignInProvider))), "{none:?}");
    set_provider(&f.admin, &provider(ISSUER)).await.unwrap();
    let nobody = set_password_sign_in(&f.admin, (TENANT_NAME, false)).await;
    assert!(is_last_local_admin(&nobody), "{nobody:?}");

    assert!(add_local_admin(&f.admin, &user(ANA)).await.unwrap().changed);
    assert!(!add_local_admin(&f.admin, &user(ANA)).await.unwrap().changed);
    let listed = list_local_admins(&f.admin, TENANT_NAME).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].email == ANA && listed[0].is_ready(), "{listed:?}");
    assert!(set_password_sign_in(&f.admin, (TENANT_NAME, false)).await.unwrap());
    assert!(!set_password_sign_in(&f.admin, (TENANT_NAME, false)).await.unwrap());
    let kept = remove_provider(&f.admin, TENANT_NAME).await;
    assert!(matches!(kept, Err(AdminError::Auth(AuthError::PasswordSignInOff))), "{kept:?}");
    assert!(set_password_sign_in(&f.admin, (TENANT_NAME, true)).await.unwrap());

    let expected = [
        by_operator("provider_set", (None, Some(ISSUER))),
        by_operator("local_admin_added", (Some(f.ana), None)),
        by_operator("password_sign_in_off", (None, None)),
        by_operator("password_sign_in_on", (None, None)),
    ];
    assert_eq!(events(&f.db.pool).await, expected);
    f.finish().await;
}

#[tokio::test]
async fn the_last_local_administrator_can_be_neither_taken_off_nor_disabled() {
    let f = Fixture::new().await;
    f.without_passwords().await;
    assert!(remove_local_admin(&f.admin, &user(BEN)).await.unwrap().changed);
    assert!(!remove_local_admin(&f.admin, &user(BEN)).await.unwrap().changed);
    let taken_off = remove_local_admin(&f.admin, &user(ANA)).await;
    assert!(is_last_local_admin(&taken_off), "{taken_off:?}");
    let disabled = disable_user(&f.admin, &user(ANA)).await;
    assert!(is_last_local_admin(&disabled), "{disabled:?}");
    assert!(disable_user(&f.admin, &user(BEN)).await.unwrap().changed);
    let listed = list_local_admins(&f.admin, TENANT_NAME).await.unwrap();
    assert!(listed.len() == 1 && listed[0].is_ready(), "{listed:?}");
    f.finish().await;
}

#[tokio::test]
async fn of_two_removals_at_once_one_is_refused() {
    let f = Fixture::new().await;
    f.without_passwords().await;
    let (ana, ben) = (user(ANA), user(BEN));
    let (first, second) =
        tokio::join!(remove_local_admin(&f.admin, &ana), remove_local_admin(&f.admin, &ben));
    assert_ne!(first.is_ok(), second.is_ok(), "{first:?} {second:?}");
    assert!(is_last_local_admin(&first) || is_last_local_admin(&second));
    assert_eq!(list_local_admins(&f.admin, TENANT_NAME).await.unwrap().len(), 1);
    f.finish().await;
}

#[tokio::test]
async fn a_user_is_linked_while_linking_is_open_and_signed_out_when_unlinked() {
    let f = Fixture::new().await;
    set_provider(&f.admin, &provider(ISSUER)).await.unwrap();
    let closed = f.sign_in_through_provider(("a-1", ANA)).await;
    assert!(matches!(closed, Err(AuthError::ProviderAccountNotLinked)), "{closed:?}");
    let one = OpenLinkRequest {
        tenant: TENANT_NAME.to_owned(),
        email: Some(ANA.to_owned()),
        directory_user: None,
        days: 7,
    };
    open_links(&f.admin, &one).await.unwrap();
    let session = f.sign_in_through_provider(("a-1", ANA)).await.unwrap();
    let linked = open_links(&f.admin, &one).await;
    let refused = matches!(linked, Err(AdminError::Auth(AuthError::ProviderAccountLinked)));
    assert!(refused, "{linked:?}");
    // Ana has a link, so only Ben is left to open it for.
    let all = OpenLinkRequest { email: None, ..one };
    let opened = open_links(&f.admin, &all).await.unwrap();
    assert_eq!(opened.users.iter().map(|user| user.0).collect::<Vec<_>>(), [f.ben]);

    assert!(remove_link(&f.admin, &user(ANA)).await.unwrap().changed);
    assert!(!remove_link(&f.admin, &user(ANA)).await.unwrap().changed);
    let ended = f.auth.authenticate(f.tenant, session.access_token.expose()).await;
    assert!(matches!(ended, Err(AuthError::TokenRefused(TokenRefusal::Revoked))), "{ended:?}");
    let unlinked = f.sign_in_through_provider(("a-1", ANA)).await;
    assert!(matches!(unlinked, Err(AuthError::ProviderAccountNotLinked)), "{unlinked:?}");

    let names: Vec<_> =
        events(&f.db.pool).await.into_iter().map(|row| (row.0, row.1, row.3)).collect();
    let operator = || Some(OS_USER.to_owned());
    let expected = [
        ("provider_set".to_owned(), None, operator()),
        ("provider_link_opened".to_owned(), Some(f.ana), operator()),
        ("provider_link_made".to_owned(), Some(f.ana), None),
        ("provider_link_opened".to_owned(), Some(f.ben), operator()),
        ("provider_link_removed".to_owned(), Some(f.ana), operator()),
    ];
    assert_eq!(names, expected);
    f.finish().await;
}

#[tokio::test]
async fn a_change_whose_event_cannot_be_written_is_not_made() {
    let f = Fixture::new().await;
    sqlx::query(
        "ALTER TABLE security_events ADD CONSTRAINT refuse_providers \
         CHECK (provider_issuer IS NULL)",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let refused = set_provider(&f.admin, &provider(ISSUER)).await;
    assert!(matches!(refused, Err(AdminError::Audit(_))), "{refused:?}");
    assert_eq!(show_provider(&f.admin, TENANT_NAME).await.unwrap(), None);
    f.finish().await;
}

#[tokio::test]
async fn an_unknown_tenant_or_user_is_named() {
    let f = Fixture::new().await;
    let elsewhere = ProviderRequest { tenant: "Nowhere".to_owned(), ..provider(ISSUER) };
    let no_tenant = set_provider(&f.admin, &elsewhere).await;
    assert!(matches!(no_tenant, Err(AdminError::UnknownTenant(_))), "{no_tenant:?}");
    let no_user = add_local_admin(&f.admin, &user("eve@example.com")).await;
    assert!(matches!(no_user, Err(AdminError::UnknownUser { .. })), "{no_user:?}");
    assert!(events(&f.db.pool).await.is_empty());
    f.finish().await;
}
