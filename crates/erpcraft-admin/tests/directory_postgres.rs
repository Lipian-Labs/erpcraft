// SPDX-License-Identifier: AGPL-3.0-only
//! `sign-in-directory set` and `check` against Postgres and erpcraft-directory's fake directory
//! (#103): a directory set, shown and removed with its security events; a check that finds every
//! server and a person, says what to change when the service account, the certificates or the
//! person are wrong, sends no password but the service account's, and writes nothing.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
#[path = "../../erpcraft-directory/tests/common/mod.rs"]
mod fake_directory;

use std::path::PathBuf;

use common::{PASSWORD, Piped, TestDb, as_operator, migrated_by_admin, unique_name};
use erpcraft_admin::AdminError;
use erpcraft_admin::cli::{
    CheckRequest, DEFAULT_ROLE, DirectoryRequest, NewAdminUser, OpenLinkRequest,
};
use erpcraft_admin::operator::Admin;
use erpcraft_admin::sign_in::{
    AccountLink, OpenedLinks, check_directory, open_links, remove_provider, set_directory,
    show_provider,
};
use erpcraft_admin::tenant::create_tenant;
use erpcraft_admin::user::create_user;
use erpcraft_auth::{ProviderChange, ProviderKind};
use erpcraft_directory::{DirectoryKind, Problem, Security, StateAnswer, UserCheck};
use fake_directory::{FakeDirectory, FakeEntry, FakeKind, FakeState};
use sqlx::postgres::PgPool;

const TENANT_NAME: &str = "Acme Ltd";
const ANA_ID: &str = "9c7c7c2b-7613-4c4d-b59b-c73ad5496e0e";
const BO_ID: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
const CY_ID: &str = "11111111-2222-3333-4444-555555555555";
const ANA_DIRECTORY_PASSWORD: &str = "Correct horse 1";
const SECRET_NAME: &str = "acme-directory";
const CA_NAME: &str = "acme-ca";

/// A migrated database with one tenant and Ana, the fake Active Directory with Ana, Bo (locked)
/// and Cy (no tenant user), and a folder of secrets with the service account's password and the
/// fake's CA.
struct Fixture {
    db: TestDb,
    admin: Admin,
    fake: FakeDirectory,
    secrets: PathBuf,
}

impl Fixture {
    async fn new() -> Self {
        let db = migrated_by_admin().await;
        let secrets = std::env::temp_dir().join(unique_name("erpcraft_secrets"));
        std::fs::create_dir_all(&secrets).unwrap();
        let admin = Admin { secrets_dir: Some(secrets.clone()), ..as_operator(&db.pool) };
        create_tenant(&admin, TENANT_NAME).await.expect("create the tenant");
        let ana = NewAdminUser {
            tenant: TENANT_NAME.to_owned(),
            email: "ana@example.com".to_owned(),
            full_name: "Ana".to_owned(),
            roles: vec![DEFAULT_ROLE.to_owned()],
        };
        create_user(&admin, &ana, &mut Piped::line(PASSWORD)).await.expect("create Ana");
        let fake = FakeDirectory::start(FakeKind::ActiveDirectory).await;
        fake.put(FakeEntry::active(ANA_ID, "ana", ANA_DIRECTORY_PASSWORD));
        fake.put(FakeEntry { state: FakeState::Locked, ..FakeEntry::active(BO_ID, "bo", "Bo 1") });
        fake.put(FakeEntry::active(CY_ID, "cy", "Cy 1"));
        std::fs::write(secrets.join(SECRET_NAME), FakeDirectory::BIND_PASSWORD).unwrap();
        std::fs::write(secrets.join(CA_NAME), fake.ca_pem()).unwrap();
        Self { db, admin, fake, secrets }
    }

    /// The fake's directory, trusting its CA unless `ca_name` is `None`.
    fn request(&self, ca_name: Option<&str>) -> DirectoryRequest {
        DirectoryRequest {
            tenant: TENANT_NAME.to_owned(),
            kind: DirectoryKind::ActiveDirectory,
            security: Security::Ldaps,
            servers: vec![self.fake.server()],
            base_dn: FakeDirectory::BASE_DN.to_owned(),
            bind_dn: FakeDirectory::BIND_DN.to_owned(),
            secret_name: SECRET_NAME.to_owned(),
            ca_name: ca_name.map(str::to_owned),
            label: Some("Contoso account".to_owned()),
        }
    }

    async fn check(
        &self,
        user: Option<&str>,
    ) -> Result<erpcraft_admin::sign_in::DirectoryCheck, AdminError> {
        let request =
            CheckRequest { tenant: TENANT_NAME.to_owned(), user: user.map(str::to_owned) };
        check_directory(&self.admin, &request).await
    }

    /// Opens linking for Ana for a day.
    async fn open_link(&self) {
        self.open_link_for(None).await.expect("open linking");
    }

    /// Opens linking for Ana for a day, for the account `directory_user` alone if given.
    async fn open_link_for(&self, directory_user: Option<&str>) -> Result<OpenedLinks, AdminError> {
        let request = OpenLinkRequest {
            tenant: TENANT_NAME.to_owned(),
            email: Some("ana@example.com".to_owned()),
            directory_user: directory_user.map(str::to_owned),
            days: 1,
        };
        open_links(&self.admin, &request).await
    }

    async fn finish(self) {
        self.fake.stop();
        let _removed = std::fs::remove_dir_all(&self.secrets);
        drop(self.admin);
        self.db.drop_db().await;
    }
}

/// How many rows the security events and the audit log hold.
async fn rows(pool: &PgPool) -> (i64, i64) {
    let sql = "SELECT (SELECT count(*) FROM security_events), (SELECT count(*) FROM audit_log)";
    sqlx::query_as(sql).fetch_one(pool).await.unwrap()
}

/// The provider events, by the operator, in order.
async fn provider_events(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT event FROM security_events WHERE event LIKE 'provider_%' ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_directory_is_set_shown_and_removed_each_with_its_event() {
    let fixture = Fixture::new().await;
    let set = set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    assert!(matches!(set.change, ProviderChange::Set), "{:?}", set.change);
    let again = set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    assert!(matches!(again.change, ProviderChange::Unchanged), "{:?}", again.change);
    let shown = show_provider(&fixture.admin, TENANT_NAME).await.unwrap().expect("a provider");
    assert_eq!(shown.secret_name, SECRET_NAME);
    assert_eq!(shown.label, "Contoso account");
    let ProviderKind::Directory(directory) = &shown.kind else {
        panic!("not a directory: {:?}", shown.kind);
    };
    assert_eq!(directory.servers, [fixture.fake.server()]);
    assert_eq!(directory.kind.as_str(), "active-directory");
    assert_eq!(directory.security.as_str(), "ldaps");
    assert_eq!(directory.ca_name.as_deref(), Some(CA_NAME));
    remove_provider(&fixture.admin, TENANT_NAME).await.unwrap();
    assert!(show_provider(&fixture.admin, TENANT_NAME).await.unwrap().is_none());
    assert_eq!(provider_events(&fixture.db.pool).await, ["provider_set", "provider_removed"]);
    fixture.finish().await;
}

#[tokio::test]
async fn a_check_finds_the_server_and_a_person_with_a_tenant_user_and_writes_nothing() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    fixture.open_link().await;
    let before = rows(&fixture.db.pool).await;
    let check = fixture.check(Some("ana")).await.unwrap();
    assert!(check.can_sign_in(), "{check:?}");
    assert_eq!(check.report.servers.len(), 1);
    assert_eq!(check.report.servers[0].problem, None);
    let user = check.tenant_user.as_ref().expect("Ana's user");
    assert_eq!((user.email.as_str(), user.is_enabled), ("ana@example.com", true));
    assert_eq!(user.link, AccountLink::Open);
    let links = sqlx::query_scalar("SELECT count(*) FROM provider_links");
    let links: i64 = links.fetch_one(&fixture.db.pool).await.unwrap();
    assert_eq!(links, 0, "the check linked somebody");
    assert_eq!(rows(&fixture.db.pool).await, before, "the check wrote a row");
    // Only the service account signed in: no person's password is ever sent by a check.
    assert!(fixture.fake.binds().iter().all(|dn| dn == FakeDirectory::BIND_DN));
    fixture.finish().await;
}

#[tokio::test]
async fn a_link_decides_before_the_email_and_an_email_needs_linking_open() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    let closed = fixture.check(Some("ana")).await.unwrap();
    assert_eq!(closed.tenant_user.as_ref().unwrap().link, AccountLink::Closed);
    assert!(!closed.can_sign_in());
    // Linked as a first sign-in would be; then her mail in the directory changes.
    let link = "INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
         SELECT u.tenant_id, u.id, p.issuer, $1, now() \
           FROM \"user\" AS u JOIN sign_in_providers AS p ON p.tenant_id = u.tenant_id \
          WHERE u.email = 'ana@example.com'";
    fixture.open_link().await;
    sqlx::query(link).bind(ANA_ID).execute(&fixture.db.pool).await.unwrap();
    let mails = vec!["ana.maria@example.com".to_owned()];
    let ana = FakeEntry::active(ANA_ID, "ana", ANA_DIRECTORY_PASSWORD);
    fixture.fake.put(FakeEntry { mails, ..ana });
    let linked = fixture.check(Some("ana")).await.unwrap();
    assert_eq!(linked.tenant_user.as_ref().unwrap().link, AccountLink::Linked);
    assert!(linked.can_sign_in(), "{linked:?}");
    // Another account with Ana's mail goes with nobody: she has her link.
    let mails = vec!["ana@example.com".to_owned()];
    fixture.fake.put(FakeEntry { mails, ..FakeEntry::active(CY_ID, "cy", "Cy 1") });
    let other = fixture.check(Some("cy")).await.unwrap();
    assert_eq!(other.tenant_user.as_ref().unwrap().link, AccountLink::Elsewhere);
    assert!(!other.can_sign_in());
    fixture.finish().await;
}

#[tokio::test]
async fn linking_opened_for_a_named_account_is_for_no_other_with_the_same_mail() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    fixture.open_link_for(Some("ana")).await.expect("open linking for her account");
    let subject = sqlx::query_scalar("SELECT subject::text FROM provider_link_windows");
    let subject: Option<String> = subject.fetch_one(&fixture.db.pool).await.unwrap();
    assert_eq!(subject.as_deref(), Some(ANA_ID));
    assert!(fixture.check(Some("ana")).await.unwrap().can_sign_in());
    // Cy gives their own entry Ana's mail.
    let mails = vec!["ana@example.com".to_owned()];
    fixture.fake.put(FakeEntry { mails, ..FakeEntry::active(CY_ID, "cy", "Cy 1") });
    let other = fixture.check(Some("cy")).await.unwrap();
    assert_eq!(other.tenant_user.as_ref().unwrap().link, AccountLink::OpenForAnother);
    assert!(!other.can_sign_in());
    assert!(fixture.fake.binds().iter().all(|dn| dn == FakeDirectory::BIND_DN));
    fixture.finish().await;
}

#[tokio::test]
async fn a_named_account_that_is_not_the_users_opens_nothing() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    let nobody = fixture.open_link_for(Some("nobody")).await.unwrap_err();
    assert!(matches!(nobody, AdminError::DirectoryAccountNotFound), "{nobody:?}");
    let other = fixture.open_link_for(Some("cy")).await.unwrap_err();
    assert!(matches!(other, AdminError::DirectoryAccountMismatch), "{other:?}");
    let windows = sqlx::query_scalar("SELECT count(*) FROM provider_link_windows");
    let windows: i64 = windows.fetch_one(&fixture.db.pool).await.unwrap();
    assert_eq!(windows, 0);
    fixture.finish().await;
}

#[tokio::test]
async fn a_name_sign_in_would_refuse_is_refused_before_anything_is_read() {
    let fixture = Fixture::new().await;
    let blank_domain = format!("{}\\ana", "d".repeat(253));
    for name in ["", "a\nb", &"a".repeat(141), &blank_domain] {
        // No directory is set yet: the name is looked at before even that.
        let refused = fixture.check(Some(name)).await.unwrap_err();
        assert!(matches!(refused, AdminError::DirectoryUserName), "{name:?}: {refused:?}");
    }
    assert!(fixture.fake.requests().is_empty());
    let longest = fixture.check(Some(&"a".repeat(140))).await.unwrap_err();
    assert!(matches!(longest, AdminError::NoDirectory(_)), "{longest:?}");
    fixture.finish().await;
}

#[tokio::test]
async fn a_locked_person_or_one_without_a_tenant_user_cannot_sign_in() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    let bo = fixture.check(Some("bo")).await.unwrap();
    assert!(!bo.can_sign_in());
    let Some(UserCheck::Found(lookup)) = &bo.report.user else { panic!("{bo:?}") };
    assert_eq!(lookup.locked, StateAnswer::Yes);
    let cy = fixture.check(Some("cy")).await.unwrap();
    assert!(!cy.can_sign_in());
    assert_eq!(cy.tenant_user, None);
    let nobody = fixture.check(Some("*")).await.unwrap();
    let Some(UserCheck::Found(lookup)) = &nobody.report.user else { panic!("{nobody:?}") };
    assert_eq!(lookup.entries, 0, "the user name was not escaped");
    fixture.finish().await;
}

#[tokio::test]
async fn a_wrong_service_password_or_an_untrusted_certificate_says_what_to_change() {
    let fixture = Fixture::new().await;
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    std::fs::write(fixture.secrets.join(SECRET_NAME), "not the password").unwrap();
    let refused = fixture.check(None).await.unwrap();
    assert_eq!(refused.report.servers[0].problem, Some(Problem::ServiceRefused(49)));
    assert!(!refused.can_sign_in());
    std::fs::write(fixture.secrets.join(SECRET_NAME), FakeDirectory::BIND_PASSWORD).unwrap();
    // Without the CA the system's roots are used, and they do not trust the fake's certificate.
    set_directory(&fixture.admin, &fixture.request(None)).await.unwrap();
    let untrusted = fixture.check(Some("ana")).await.unwrap();
    assert!(matches!(untrusted.report.servers[0].problem, Some(Problem::Tls(_))), "{untrusted:?}");
    assert_eq!(untrusted.report.user, Some(UserCheck::NoServer));
    assert!(fixture.fake.binds().iter().all(|dn| dn == FakeDirectory::BIND_DN));
    fixture.finish().await;
}

#[tokio::test]
async fn a_check_needs_the_secrets_folder_its_files_and_a_directory() {
    let fixture = Fixture::new().await;
    let none = fixture.check(None).await.unwrap_err();
    assert!(matches!(none, AdminError::NoDirectory(_)), "{none:?}");
    set_directory(&fixture.admin, &fixture.request(Some(CA_NAME))).await.unwrap();
    let without_folder = Admin { secrets_dir: None, ..fixture.admin.clone() };
    let request = CheckRequest { tenant: TENANT_NAME.to_owned(), user: None };
    let error = check_directory(&without_folder, &request).await.unwrap_err();
    assert!(matches!(error, AdminError::SecretsDirMissing), "{error:?}");
    assert!(error.to_string().starts_with("ERPCRAFT_SECRETS_DIR is not set"));
    std::fs::remove_file(fixture.secrets.join(SECRET_NAME)).unwrap();
    let missing = fixture.check(None).await.unwrap_err();
    assert!(matches!(missing, AdminError::Secret(_)), "{missing:?}");
    assert!(!missing.to_string().contains(&*fixture.secrets.to_string_lossy()));
    fixture.finish().await;
}
