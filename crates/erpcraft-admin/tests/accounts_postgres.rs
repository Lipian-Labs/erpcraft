// SPDX-License-Identifier: AGPL-3.0-only
//! The set-up program's audit rows and its commands on an existing user, against Postgres (#94):
//! what `tenant create`, `user create`, `user disable`, `user enable`, `user reset-password` and
//! `user reset-two-factor` leave in `audit_log` and `security_events` (the program, the
//! operating-system account, the record, the change, and never a password or its hash); a
//! disabled user refused at sign-in and signing in again once enabled; a new password that signs
//! in where the old one does not, with the old sessions ended; a two-factor sign-in turned off,
//! with the old sessions ended; and a user or tenant that does not exist, refused by name with
//! nothing written.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use common::{NotAsked, OS_USER, PASSWORD, Piped, TestDb, as_operator, migrated_by_admin};
use erpcraft_admin::cli::{DEFAULT_ROLE, NewAdminUser, UserRef};
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::user::{
    Switched, UserAccount, create_user, disable_user, enable_user, reset_password, reset_two_factor,
};
use erpcraft_admin::{AdminError, Exit};
use erpcraft_auth::clock::{Clock as _, SystemClock};
use erpcraft_auth::password::Password;
use erpcraft_auth::{
    AuthError, AuthService, BeginTwoFactor, CredentialRefusal, Principal, SecondFactor,
    SessionTokens, SignIn, TenantId, TokenRefusal, TwoFactorKey, UseTwoFactor, UserId,
    two_factor_code,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPool;

const TENANT_NAME: &str = "Acme Ltd";
const EMAIL: &str = "ana@example.com";
/// The program's name in a row's `system_actor`.
const PROGRAM: &str = "erpcraft_admin";
/// The password `user reset-password` is given.
const NEW_PASSWORD: &str = "four fresh words entirely";
/// The servers' two-factor key in these tests.
const TWO_FACTOR_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
/// How an argon2id hash starts, wherever it is stored.
const HASH_PREFIX: &str = "$argon2";

/// An audit row: user, system actor, account, record type, record id, record name, operation,
/// changes.
type AuditRow =
    (Option<i64>, Option<String>, Option<String>, String, i64, Option<String>, String, String);

/// A security event: event, user, acting user, system actor, account.
type EventRow = (String, i64, Option<i64>, Option<String>, Option<String>);

/// A migrated database with [`TENANT_NAME`] and the user [`EMAIL`], whose password is
/// [`PASSWORD`], both made by the program.
struct Fixture {
    db: TestDb,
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
        Self { db, tenant: TenantId(tenant.id), user, auth }
    }

    async fn sign_in(&self, password: &str) -> Result<SessionTokens, AuthError> {
        let sign_in = SignIn {
            email: EMAIL,
            password: Password::new(password.to_owned()),
            client_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            second_factor: SecondFactor::NONE,
        };
        self.auth.sign_in(self.tenant, sign_in).await
    }

    /// Turns on two-factor sign-in for the user, signed in as `tokens`, with `key`.
    async fn turn_on_two_factor(&self, tokens: &SessionTokens, key: &TwoFactorKey) {
        let principal = Principal { tenant_id: self.tenant, user_id: UserId(self.user.id) };
        let (access_token, client_address) =
            (tokens.access_token.expose(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        let current_password = Some(Password::new(PASSWORD.to_owned()));
        let begin = BeginTwoFactor {
            principal,
            access_token,
            current_password,
            directory_account: None,
            client_address,
            key,
        };
        let setup = self.auth.begin_two_factor(begin).await.expect("begin the set-up");
        let code = two_factor_code(setup.secret_base32(), SystemClock.now()).expect("a code");
        let (code, key) = (code.as_str(), Some(key));
        let confirm = UseTwoFactor { principal, access_token, code, client_address, key };
        let setup_id = Some(setup.setup_id());
        self.auth.confirm_two_factor(confirm, setup_id).await.expect("confirm the set-up");
    }

    /// Why the access token of `tokens` is refused now.
    async fn access_refusal(&self, tokens: &SessionTokens) -> TokenRefusal {
        match self.auth.authenticate(self.tenant, tokens.access_token.expose()).await {
            Err(AuthError::TokenRefused(refusal)) => refusal,
            other => panic!("expected a refused token, got {other:?}"),
        }
    }
}

/// The user of [`Fixture`], as a command names them.
fn ana() -> UserRef {
    UserRef { tenant: TENANT_NAME.to_owned(), email: EMAIL.to_owned() }
}

async fn audit_rows(pool: &PgPool) -> Vec<AuditRow> {
    sqlx::query_as(
        "SELECT user_id, system_actor, os_user, record_type, record_id, record_name, operation, \
                changes::text \
           FROM audit_log ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the audit rows")
}

async fn event_rows(pool: &PgPool) -> Vec<EventRow> {
    sqlx::query_as(
        "SELECT event, user_id, actor_user_id, system_actor, os_user \
           FROM security_events ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("read the security events")
}

/// Every audit row and security event as text, to look for what must never be in one.
async fn everything_written(pool: &PgPool) -> String {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT a::text FROM audit_log AS a UNION ALL SELECT s::text FROM security_events AS s",
    )
    .fetch_all(pool)
    .await
    .expect("read both tables as text");
    rows.join("\n")
}

/// Checks that `row` was written for the operator, on `record` with `operation`, and gives its
/// changes as a value (so key order and spacing do not matter).
fn changes_of(row: &AuditRow, record: (&str, i64, Option<&str>), operation: &str) -> Value {
    let actor = (None, Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()));
    assert_eq!((row.0, row.1.clone(), row.2.clone()), actor);
    assert_eq!((row.3.as_str(), row.4, row.5.as_deref()), record);
    assert_eq!(row.6, operation);
    serde_json::from_str(&row.7).expect("the changes are JSON")
}

/// The change of `enabled` an audit row holds.
fn enabled_change(old: bool, new: bool) -> Value {
    let field = json!({"kind": "value", "field": "enabled", "old": old, "new": new});
    json!({"fields": [field], "rows": []})
}

/// The security event of the operator turning off the two-factor sign-in of `user`.
fn two_factor_reset(user: i64) -> EventRow {
    ("two_factor_reset".to_owned(), user, None, Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()))
}

/// The security event of the operator setting the password of `user`.
fn password_set(user: i64) -> EventRow {
    ("password_reset".to_owned(), user, None, Some(PROGRAM.to_owned()), Some(OS_USER.to_owned()))
}

#[tokio::test]
async fn a_new_tenant_and_a_new_user_each_leave_an_audit_row_naming_the_operator() {
    let f = Fixture::new().await;
    let audit = audit_rows(&f.db.pool).await;
    let events = event_rows(&f.db.pool).await;
    let written = everything_written(&f.db.pool).await;
    f.db.drop_db().await;

    assert_eq!(audit.len(), 2, "{audit:?}");
    let tenant = changes_of(&audit[0], ("tenants", f.tenant.0, Some(TENANT_NAME)), "create");
    let name = json!({"kind": "value", "field": "name", "old": null, "new": "Acme Ltd"});
    assert_eq!(tenant, json!({"fields": [name], "rows": []}));
    // A user is named by their email, a personal field: the row keeps no record name, and says
    // only that the email, the full name and the name were set.
    let user = changes_of(&audit[1], ("user", f.user.id, None), "create");
    let fields = json!([
        {"kind": "personal", "field": "email"},
        {"kind": "personal", "field": "full_name"},
        {"kind": "value", "field": "enabled", "old": null, "new": true},
        {"kind": "value", "field": "user_type", "old": null, "new": "Staff"},
        {"kind": "personal", "field": "name"},
    ]);
    let role = json!({"kind": "value", "field": "role", "old": null, "new": "System Manager"});
    let rows = json!([{"table": "roles", "idx": 1, "row": "added", "fields": [role]}]);
    assert_eq!(user, json!({"fields": fields, "rows": rows}));
    assert_eq!(events, [password_set(f.user.id)]);
    for secret in [PASSWORD, HASH_PREFIX, EMAIL, "Ana Example"] {
        assert!(!written.contains(secret), "a row holds {secret:?}");
    }
}

#[tokio::test]
async fn a_disabled_user_is_refused_at_sign_in_and_an_enabled_one_signs_in_again() {
    let f = Fixture::new().await;
    let admin = as_operator(&f.db.pool);
    let before = f.sign_in(PASSWORD).await.expect("sign in while enabled");
    let disabled = disable_user(&admin, &ana()).await;
    let refused = f.sign_in(PASSWORD).await;
    let old_session = f.access_refusal(&before).await;
    let disabled_again = disable_user(&admin, &ana()).await;
    let enabled = enable_user(&admin, &ana()).await;
    let after = f.sign_in(PASSWORD).await;
    let enabled_again = enable_user(&admin, &ana()).await;
    let audit = audit_rows(&f.db.pool).await;
    let events = event_rows(&f.db.pool).await;
    f.db.drop_db().await;

    let changed = Switched { user: f.user.clone(), changed: true };
    let unchanged = Switched { user: f.user.clone(), changed: false };
    assert_eq!(disabled.expect("disable"), changed);
    // Refused as a wrong password is: the same error, whose text names no reason.
    let refusal = refused.expect_err("a disabled user does not sign in");
    assert!(
        matches!(refusal, AuthError::InvalidCredentials(CredentialRefusal::UserDisabled)),
        "{refusal:?}"
    );
    let wrong_password = AuthError::InvalidCredentials(CredentialRefusal::WrongPassword);
    assert_eq!(refusal.to_string(), wrong_password.to_string());
    assert_eq!(old_session, TokenRefusal::Revoked);
    assert_eq!(disabled_again.expect("disable again"), unchanged);
    assert_eq!(enabled.expect("enable"), changed);
    assert!(after.is_ok(), "an enabled user signs in again: {after:?}");
    assert_eq!(enabled_again.expect("enable again"), unchanged);
    // The tenant, the user, the disable and the enable: a command that changed nothing left none.
    assert_eq!(audit.len(), 4, "{audit:?}");
    let record = ("user", f.user.id, None);
    assert_eq!(changes_of(&audit[2], record, "change"), enabled_change(true, false));
    assert_eq!(changes_of(&audit[3], record, "change"), enabled_change(false, true));
    assert_eq!(events, [password_set(f.user.id)]);
}

#[tokio::test]
async fn a_reset_password_signs_in_and_the_old_one_and_the_old_sessions_do_not() {
    let f = Fixture::new().await;
    let admin = as_operator(&f.db.pool);
    let before = f.sign_in(PASSWORD).await.expect("sign in with the first password");
    let reset = reset_password(&admin, &ana(), &mut Piped::line(NEW_PASSWORD)).await;
    let with_old = f.sign_in(PASSWORD).await;
    let with_new = f.sign_in(NEW_PASSWORD).await;
    let old_session = f.access_refusal(&before).await;
    let old_refresh = f.auth.refresh(f.tenant, before.refresh_token.expose()).await;
    let audit = audit_rows(&f.db.pool).await;
    let events = event_rows(&f.db.pool).await;
    let written = everything_written(&f.db.pool).await;
    f.db.drop_db().await;

    assert_eq!(reset.expect("reset the password"), f.user);
    let refusal = with_old.expect_err("the old password does not sign in");
    assert!(
        matches!(refusal, AuthError::InvalidCredentials(CredentialRefusal::WrongPassword)),
        "{refusal:?}"
    );
    assert!(with_new.is_ok(), "the new password signs in: {with_new:?}");
    assert_eq!(old_session, TokenRefusal::Revoked);
    assert!(
        matches!(old_refresh, Err(AuthError::TokenRefused(TokenRefusal::Revoked))),
        "{old_refresh:?}"
    );
    // No field of the user changed, so the audit log has no new row: the event says it.
    assert_eq!(audit.len(), 2, "{audit:?}");
    assert_eq!(events, [password_set(f.user.id), password_set(f.user.id)]);
    for secret in [PASSWORD, NEW_PASSWORD, HASH_PREFIX] {
        assert!(!written.contains(secret), "a row holds {secret:?}");
    }
}

#[tokio::test]
async fn a_weak_new_password_is_refused_and_the_old_one_still_signs_in() {
    let f = Fixture::new().await;
    let admin = as_operator(&f.db.pool);
    let refused = reset_password(&admin, &ana(), &mut Piped::line("too short")).await;
    let with_old = f.sign_in(PASSWORD).await;
    let events = event_rows(&f.db.pool).await;
    f.db.drop_db().await;

    let error = refused.expect_err("a weak password is refused");
    assert!(matches!(error, AdminError::Auth(AuthError::WeakPassword(_))), "{error:?}");
    assert!(with_old.is_ok(), "{with_old:?}");
    assert_eq!(events, [password_set(f.user.id)]);
}

#[tokio::test]
async fn a_user_or_tenant_that_does_not_exist_is_refused_by_name_with_nothing_written() {
    let f = Fixture::new().await;
    let admin = as_operator(&f.db.pool);
    // Typed with capitals and spaces: looked up trimmed and lower-cased, as users are stored.
    let typed = " Nobody@Example.com ".to_owned();
    let nobody = UserRef { tenant: TENANT_NAME.to_owned(), email: typed };
    let elsewhere = UserRef { tenant: "Nobody Ltd".to_owned(), email: EMAIL.to_owned() };
    let disabled = disable_user(&admin, &nobody).await;
    let enabled = enable_user(&admin, &nobody).await;
    let reset = reset_password(&admin, &nobody, &mut NotAsked).await;
    let no_tenant = disable_user(&admin, &elsewhere).await;
    let reset_elsewhere = reset_password(&admin, &elsewhere, &mut NotAsked).await;
    let audit = audit_rows(&f.db.pool).await;
    let events = event_rows(&f.db.pool).await;
    let still_signs_in = f.sign_in(PASSWORD).await;
    f.db.drop_db().await;

    let expected = "the tenant \"Acme Ltd\" has no user with the email \"nobody@example.com\"; \
                    nothing changed";
    for refused in [disabled.map(|_| ()), enabled.map(|_| ()), reset.map(|_| ())] {
        let error = refused.expect_err("no such user");
        assert!(matches!(error, AdminError::UnknownUser { .. }), "{error:?}");
        assert_eq!(error.to_string(), expected);
        assert_eq!(error.exit(), Exit::Failure);
    }
    for refused in [no_tenant.map(|_| ()), reset_elsewhere.map(|_| ())] {
        let error = refused.expect_err("no such tenant");
        assert!(matches!(error, AdminError::UnknownTenant(ref name) if name == "Nobody Ltd"));
        assert_eq!(error.to_string(), "no tenant is named \"Nobody Ltd\"");
        assert_eq!(error.exit(), Exit::Failure);
    }
    assert_eq!(audit.len(), 2, "{audit:?}");
    assert_eq!(events, [password_set(f.user.id)]);
    assert!(still_signs_in.is_ok(), "{still_signs_in:?}");
}

#[tokio::test]
async fn a_reset_two_factor_lets_the_password_alone_sign_in_and_ends_the_old_sessions() {
    let f = Fixture::new().await;
    let admin = as_operator(&f.db.pool);
    let key = TwoFactorKey::from_hex(TWO_FACTOR_KEY).unwrap();
    let before = f.sign_in(PASSWORD).await.expect("sign in before the set-up");
    f.turn_on_two_factor(&before, &key).await;
    let without_code = f.sign_in(PASSWORD).await;
    let reset = reset_two_factor(&admin, &ana()).await;
    let after = f.sign_in(PASSWORD).await;
    let old_session = f.access_refusal(&before).await;
    let again = reset_two_factor(&admin, &ana()).await;
    let events = event_rows(&f.db.pool).await;
    let secrets: i64 = sqlx::query_scalar("SELECT count(*) FROM two_factor_secrets")
        .fetch_one(&f.db.pool)
        .await
        .unwrap();
    f.db.drop_db().await;

    let refusal = without_code.expect_err("the password alone does not sign in");
    assert!(matches!(refusal, AuthError::SecondFactorRequired), "{refusal:?}");
    assert_eq!(reset.expect("reset the factor"), Switched { user: f.user.clone(), changed: true });
    assert!(after.is_ok(), "the password alone signs in again: {after:?}");
    assert_eq!(old_session, TokenRefusal::Revoked);
    // A second run finds nothing to do and writes nothing.
    assert_eq!(again.expect("run it again"), Switched { user: f.user.clone(), changed: false });
    assert_eq!(secrets, 0);
    let enabled = ("two_factor_enabled".to_owned(), f.user.id, Some(f.user.id), None, None);
    assert_eq!(events, [password_set(f.user.id), enabled, two_factor_reset(f.user.id)]);
}
