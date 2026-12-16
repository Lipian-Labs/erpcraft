// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's directory as its sign-in provider, against the migrated database
//! (`migrations/20261226090000_sign_in_directories.sql`, #103): the settings erpcraft-auth keeps
//! as the tables' owner, which changes keep the account links and which do not, every guard of
//! the migration with the change it refuses, the application role unable to write a setting, and
//! a provider from before the migration read as an OpenID Connect one. Built only with
//! `--features postgres-tests`.
//!
//! The sign-in itself is in `directory_sign_in.rs`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod directory_fixture;
mod provider_fixture;

use erpcraft_auth::{
    AuthError, DirectoryKind, DirectorySecurity, NewSignInDirectory, NewSignInProvider,
    ProviderChange, ProviderFieldError, ProviderKind, SubjectClaim, TokenRefusal,
};

use common::{CHECK_VIOLATION, FOREIGN_KEY_VIOLATION, INSUFFICIENT_PRIVILEGE, TestDb, sqlstate};
use directory_fixture::{
    BASE_DN, DIRECTORY_ID, DIRECTORY_ISSUER, OTHER_BASE_DN, OTHER_DIRECTORY_ISSUER, account,
    directory, servers,
};
use provider_fixture::{EMAIL, Fixture, HERE, ISSUER, SUBJECT, identity, token_refusal};

/// The migration before this one.
const BEFORE_DIRECTORIES: i64 = 20_261_225_090_000;

/// A tenant with an OpenID Connect provider, as a database before the migration held it.
const PROVIDER_FROM_BEFORE: &str = "\
    INSERT INTO tenants (name) VALUES ('Acme'); \
    INSERT INTO sign_in_providers \
        (tenant_id, issuer, client_id, secret_name, label, subject_claim) \
    SELECT id, 'https://id.example', 'erpcraft', 'acme', 'Acme account', 'sub' FROM tenants";

/// Runs `statement` on the pool as the owner, in a transaction of its own, and gives the SQLSTATE
/// of the refusal, at the statement or at the commit.
async fn refusal_of(f: &Fixture, statement: &'static str) -> Option<String> {
    let mut tx = f.db.pool.begin().await.unwrap();
    if let Err(error) = sqlx::query(statement).execute(&mut *tx).await {
        return sqlstate(&error);
    }
    tx.commit().await.err().as_ref().and_then(sqlstate)
}

#[tokio::test]
async fn a_directory_is_kept_with_its_issuer_made_from_its_base() {
    let f = Fixture::new().await;
    let set = f.set_directory(&directory(&servers(), BASE_DN)).await.unwrap();
    assert_eq!(set.change, ProviderChange::Set);
    assert_eq!(set.settings.issuer, DIRECTORY_ISSUER);
    let read = f.app.sign_in_provider(HERE).await.unwrap().unwrap();
    assert_eq!(read, set.settings);
    let ProviderKind::Directory(settings) = read.kind else { panic!("not a directory") };
    assert_eq!(settings.kind, DirectoryKind::ActiveDirectory);
    assert_eq!(settings.security, DirectorySecurity::Ldaps);
    assert_eq!((settings.servers, settings.base_dn.as_str()), (servers(), BASE_DN));
    assert_eq!(read.label, "Contoso");
    let again = f.set_directory(&directory(&servers(), BASE_DN)).await.unwrap();
    assert_eq!(again.change, ProviderChange::Unchanged);
    f.finish().await;
}

#[tokio::test]
async fn other_servers_a_service_account_or_a_ca_keep_the_links() {
    let f = Fixture::with_open_directory_link().await;
    f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let moved = vec!["dc9.contoso.com".to_owned()];
    let new = NewSignInDirectory {
        security: DirectorySecurity::StartTls,
        bind_dn: "CN=erpcraft-2,OU=Service,DC=Contoso,DC=com",
        secret_name: "contoso-ldap-2",
        ca_name: Some("contoso-ca"),
        label: None,
        ..directory(&moved, BASE_DN)
    };
    let set = f.set_directory(&new).await.unwrap();
    assert_eq!((set.change, set.unlinked.len()), (ProviderChange::Changed, 0));
    assert_eq!(set.settings.label, "Contoso", "a label left out stays");
    // The same base in other letters is the same issuer.
    let shouted = f.set_directory(&directory(&moved, "dc=contoso,dc=COM")).await.unwrap();
    assert_eq!(shouted.unlinked.len(), 0);
    assert!(f.directory_sign_in_as(&account(DIRECTORY_ID, None)).await.is_ok());
    f.finish().await;
}

#[tokio::test]
async fn another_base_or_kind_removes_the_links_and_ends_the_sessions() {
    let f = Fixture::with_open_directory_link().await;
    let session = f.directory_sign_in_as(&account(DIRECTORY_ID, Some(EMAIL))).await.unwrap();
    let set = f.set_directory(&directory(&servers(), OTHER_BASE_DN)).await.unwrap();
    assert_eq!(set.settings.issuer, OTHER_DIRECTORY_ISSUER);
    assert_eq!(set.unlinked, vec![f.user]);
    let ended = f.app.authenticate(HERE, session.access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    assert_eq!(f.db.count("provider_links").await, 0);

    // Another kind at the same base: its ids are others, so an old link would lock its user out.
    f.open_link(f.user).await;
    let mut there = account(DIRECTORY_ID, Some(EMAIL));
    OTHER_DIRECTORY_ISSUER.clone_into(&mut there.issuer);
    let session = f.directory_sign_in_as(&there).await.unwrap();
    let servers = servers();
    let openldap = NewSignInDirectory {
        kind: DirectoryKind::OpenLdap,
        label: None,
        ..directory(&servers, OTHER_BASE_DN)
    };
    let set = f.set_directory(&openldap).await.unwrap();
    assert_eq!((set.unlinked, set.settings.label.as_str()), (vec![f.user], "OpenLDAP"));
    let ended = f.app.authenticate(HERE, session.access_token.expose()).await;
    assert_eq!(token_refusal(ended), TokenRefusal::Revoked);
    f.finish().await;
}

#[tokio::test]
async fn a_directory_and_an_openid_connect_provider_replace_each_other() {
    let f = Fixture::with_provider().await;
    f.open_link(f.user).await;
    f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    let set = f.set_directory(&directory(&servers(), BASE_DN)).await.unwrap();
    assert_eq!((set.change, set.unlinked), (ProviderChange::Changed, vec![f.user]));
    assert_eq!(f.db.count("sign_in_directories").await, 1);

    let set = f.set_provider(ISSUER).await;
    assert_eq!(set.settings.kind.subject_claim(), Some(SubjectClaim::Sub));
    assert_eq!(f.db.count("sign_in_directories").await, 0, "the directory went with it");
    f.finish().await;
}

#[tokio::test]
async fn a_removed_directory_takes_its_settings_with_it() {
    let f = Fixture::with_directory().await;
    let mut tx = f.db.pool.begin().await.unwrap();
    let removed = f.owner.remove_sign_in_provider_on(&mut tx, HERE).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(removed.issuer, DIRECTORY_ISSUER);
    assert_eq!(f.db.count("sign_in_directories").await, 0);
    assert_eq!(f.app.sign_in_provider(HERE).await.unwrap(), None);
    f.finish().await;
}

#[tokio::test]
async fn a_directory_setting_out_of_shape_is_named_and_nothing_is_written() {
    let f = Fixture::new().await;
    let servers = servers();
    let base = directory(&servers, BASE_DN);
    for (new, field) in [
        (directory(&[], BASE_DN), ProviderFieldError::Servers),
        (directory(&servers, "contoso"), ProviderFieldError::BaseDn),
        (directory(&servers, "DC=con\0toso"), ProviderFieldError::BaseDn),
        (NewSignInDirectory { bind_dn: " CN=x", ..base }, ProviderFieldError::BindDn),
        (NewSignInDirectory { ca_name: Some("A CA"), ..base }, ProviderFieldError::CaName),
    ] {
        let refused = f.set_directory(&new).await;
        let is_named = matches!(refused, Err(AuthError::InvalidProvider(found)) if found == field);
        assert!(is_named, "{refused:?}");
    }
    assert_eq!(f.db.count("sign_in_providers").await, 0);
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_directory_settings_out_of_shape() {
    let f = Fixture::with_directory().await;
    for statement in [
        "UPDATE sign_in_directories SET kind = 'novell'",
        "UPDATE sign_in_directories SET security = 'plain'",
        "UPDATE sign_in_directories SET security = 'ldap'",
        "UPDATE sign_in_directories SET servers = '{}'",
        "UPDATE sign_in_directories SET servers = '{a,b,c,d,e,f}'",
        "UPDATE sign_in_directories SET servers = '{\"ldap://dc1.contoso.com\"}'",
        "UPDATE sign_in_directories SET servers = '{\"dc1 dc2\"}'",
        "UPDATE sign_in_directories SET servers = ARRAY['dc1', NULL]",
        "UPDATE sign_in_directories SET servers = '{{dc1},{dc2}}'",
        "UPDATE sign_in_directories SET bind_dn = ' CN=erpcraft'",
        "UPDATE sign_in_directories SET bind_dn = 'erpcraft'",
        "UPDATE sign_in_directories SET bind_dn = E'CN=erp\\ncraft'",
        "UPDATE sign_in_directories SET ca_name = 'The CA'",
    ] {
        let state = refusal_of(&f, statement).await;
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_a_provider_whose_kind_and_settings_disagree() {
    let f = Fixture::with_provider().await;
    for statement in [
        "UPDATE sign_in_providers SET kind = 'saml'",
        "UPDATE sign_in_providers SET client_id = NULL",
        "UPDATE sign_in_providers SET subject_claim = NULL",
        // A directory's issuer for an OpenID Connect provider.
        "UPDATE sign_in_providers SET issuer = 'ldap:dc=contoso,dc=com'",
        // OpenID Connect's settings kept on a directory, and a directory's issuer out of shape.
        "UPDATE sign_in_providers SET kind = 'ldap', issuer = 'ldap:dc=contoso,dc=com'",
        "UPDATE sign_in_providers SET kind = 'ldap', client_id = NULL, subject_claim = NULL, \
                issuer = 'ldap:DC=Contoso,DC=com'",
        "UPDATE sign_in_providers SET kind = 'ldap', client_id = NULL, subject_claim = NULL, \
                issuer = 'https://id.example'",
        "UPDATE sign_in_providers SET kind = 'ldap', client_id = NULL, subject_claim = NULL, \
                issuer = 'ldap:contoso'",
    ] {
        let state = refusal_of(&f, statement).await;
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    f.finish().await;
}

#[tokio::test]
async fn postgres_keeps_a_directory_provider_and_its_settings_together_at_commit() {
    let f = Fixture::with_directory().await;
    let refused_at_commit = [
        // The directory's settings without its provider being a directory.
        "UPDATE sign_in_providers SET kind = 'oidc', client_id = 'erpcraft', \
                subject_claim = 'sub', issuer = 'https://id.example'",
        // A directory provider without its settings.
        "DELETE FROM sign_in_directories",
        // An issuer that is not the base's.
        "UPDATE sign_in_directories SET base_dn = 'DC=Acme,DC=com'",
        "UPDATE sign_in_providers SET issuer = 'ldap:dc=acme,dc=com'",
    ];
    for statement in refused_at_commit {
        let state = refusal_of(&f, statement).await;
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{statement}");
    }
    // The provider gone, its settings left behind.
    let orphan = refusal_of(&f, "DELETE FROM sign_in_providers").await;
    assert!(
        matches!(orphan.as_deref(), Some(CHECK_VIOLATION | FOREIGN_KEY_VIOLATION)),
        "{orphan:?}"
    );
    // Changed together, they pass.
    let together = "UPDATE sign_in_directories SET base_dn = 'DC=Acme,DC=com'; \
         UPDATE sign_in_providers SET issuer = 'ldap:dc=acme,dc=com'";
    sqlx::raw_sql(together).execute(&f.db.pool).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_directory_settings_for_an_openid_connect_provider() {
    let f = Fixture::with_provider().await;
    let statement = "INSERT INTO sign_in_directories \
           (tenant_id, kind, security, servers, base_dn, bind_dn) \
         VALUES (1, 'openldap', 'starttls', '{ldap.contoso.com}', 'dc=contoso,dc=com', \
                 'cn=erpcraft,dc=contoso,dc=com')";
    assert_eq!(refusal_of(&f, statement).await.as_deref(), Some(CHECK_VIOLATION));
    f.finish().await;
}

#[tokio::test]
async fn the_application_role_reads_the_directory_but_writes_no_setting() {
    let f = Fixture::with_directory().await;
    let mut app = f.db.connect_as_app().await;
    let servers: Vec<String> = sqlx::query_scalar("SELECT servers FROM sign_in_directories")
        .fetch_one(&mut app)
        .await
        .unwrap();
    assert_eq!(servers, directory_fixture::servers());
    for statement in [
        "INSERT INTO sign_in_directories (tenant_id, kind, security, servers, base_dn, bind_dn) \
         VALUES (1, 'openldap', 'starttls', '{evil.example}', 'dc=evil', 'cn=evil')",
        "UPDATE sign_in_directories SET servers = '{evil.example}'",
        "UPDATE sign_in_directories SET ca_name = NULL",
        "DELETE FROM sign_in_directories",
        "UPDATE sign_in_providers SET kind = 'ldap'",
        "UPDATE directory_sign_ins SET started_at = started_at - interval '1 hour'",
        "UPDATE directory_sign_ins SET user_name = 'somebody'",
        "SELECT sign_in_directory_matches(1)",
    ] {
        let refused = sqlx::query(statement).execute(&mut app).await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(INSUFFICIENT_PRIVILEGE), "{statement}");
    }
    drop(app);
    f.finish().await;
}

#[tokio::test]
async fn postgres_refuses_a_sign_in_under_way_out_of_shape() {
    let f = Fixture::with_directory().await;
    for name in ["", " ana", "ana ", "an\na"] {
        let refused = sqlx::query(
            "INSERT INTO directory_sign_ins (tenant_id, user_name, client_address, started_at) \
             VALUES (1, $1, '192.0.2.1', now())",
        )
        .bind(name)
        .execute(&f.db.pool)
        .await;
        let state = refused.err().as_ref().and_then(sqlstate);
        assert_eq!(state.as_deref(), Some(CHECK_VIOLATION), "{name:?}");
    }
    f.finish().await;
}

#[tokio::test]
async fn a_provider_from_before_the_migration_is_an_openid_connect_one() {
    let (db, rest) = TestDb::migrated_over(BEFORE_DIRECTORIES, PROVIDER_FROM_BEFORE).await;
    rest.expect("the migration runs over a provider");
    let kind: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT kind::text, client_id::text, subject_claim::text FROM sign_in_providers",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(kind, ("oidc".to_owned(), Some("erpcraft".to_owned()), Some("sub".to_owned())));
    db.drop_db().await;
}

#[tokio::test]
async fn an_openid_connect_provider_set_after_the_migration_reads_back() {
    let f = Fixture::new().await;
    let new = NewSignInProvider {
        issuer: ISSUER,
        client_id: "erpcraft",
        secret_name: "acme",
        label: Some("Acme account"),
    };
    let mut tx = f.db.pool.begin().await.unwrap();
    let set = f.owner.set_sign_in_provider_on(&mut tx, (HERE, &new)).await.unwrap();
    tx.commit().await.unwrap();
    let expected = ProviderKind::OpenIdConnect {
        client_id: "erpcraft".to_owned(),
        subject_claim: SubjectClaim::Sub,
    };
    assert_eq!(set.settings.kind, expected);
    assert_eq!(f.app.sign_in_provider(HERE).await.unwrap(), Some(set.settings));
    f.finish().await;
}
