// SPDX-License-Identifier: AGPL-3.0-only
//! A tenant's rule that requires two-factor sign-in, against the migrated database
//! (`migrations/20261229090000_require_two_factor.sql`): the operator sets it as the tables' owner,
//! and erpcraft-auth reads it as the application role. Nobody is covered by default; everyone, or
//! the System Managers alone; a session older than the rule is held to it; someone who signs in
//! only through an OpenID Connect provider is not covered; turning the factor off is refused while
//! covered and spends no code; one tenant's rule leaves another's users alone. Built only with
//! `--features postgres-tests`.

// Marks the whole file as test code, so clippy.toml's test allowances cover the helpers too.
#![cfg(test)]

mod common;
mod provider_fixture;
mod two_factor_fixture;

use erpcraft_auth::{AuthError, Principal, SessionTokens, TenantId, TwoFactorRule, UserId};

use common::{OTHER_TENANT, TENANT, add_other_tenant, begin_for};
use provider_fixture::{EMAIL, Fixture, HERE, OTHER_EMAIL, SUBJECT, identity, make_system_manager};
use two_factor_fixture::key;

/// A tenant id no tenant has.
const NO_TENANT: i64 = 999;

/// Sets tenant `tenant`'s rule as the tables' owner, in a transaction of its own.
async fn set_rule(f: &Fixture, (tenant, rule): (i64, TwoFactorRule)) -> Result<bool, AuthError> {
    let mut tx = begin_for(&f.db.pool, tenant).await;
    let changed = f.owner.set_two_factor_rule_on(&mut tx, (TenantId(tenant), rule)).await?;
    tx.commit().await.unwrap();
    Ok(changed)
}

/// Tenant `tenant`'s rule, as the tables' owner reads it.
async fn rule_of(f: &Fixture, tenant: i64) -> TwoFactorRule {
    let mut tx = begin_for(&f.db.pool, tenant).await;
    let rule = f.owner.two_factor_rule_on(&mut tx, TenantId(tenant)).await.unwrap();
    tx.rollback().await.unwrap();
    rule
}

/// Whether `session` may be used for nothing but turning the factor on.
async fn must_set_up(f: &Fixture, session: &SessionTokens) -> bool {
    let checked = f.app.authenticate_session(HERE, session.access_token.expose()).await;
    checked.expect("a live session").must_set_up_second_factor
}

/// Whether the rule requires `user`'s factor, as their status says.
async fn is_required(f: &Fixture, user: UserId) -> bool {
    let principal = Principal { tenant_id: HERE, user_id: user };
    f.app.two_factor_status(principal, Some(&key())).await.unwrap().is_required
}

#[tokio::test]
async fn the_rule_is_nobody_until_set_and_a_change_says_whether_it_changed() {
    let f = Fixture::new().await;
    let at_first = rule_of(&f, TENANT).await;
    let set = set_rule(&f, (TENANT, TwoFactorRule::Everyone)).await;
    let again = set_rule(&f, (TENANT, TwoFactorRule::Everyone)).await;
    let now = rule_of(&f, TENANT).await;
    let nowhere = set_rule(&f, (NO_TENANT, TwoFactorRule::Everyone)).await;
    f.finish().await;

    assert_eq!(at_first, TwoFactorRule::Nobody);
    assert!(set.unwrap());
    assert!(!again.unwrap(), "already so: nothing changed");
    assert_eq!(now, TwoFactorRule::Everyone);
    assert!(matches!(nowhere, Err(AuthError::NotFound)), "{nowhere:?}");
}

#[tokio::test]
async fn by_default_nobody_is_held_to_it() {
    let f = Fixture::new().await;
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let held = must_set_up(&f, &session).await;
    let required = is_required(&f, f.user).await;
    f.finish().await;

    assert!(!held);
    assert!(!required);
}

#[tokio::test]
async fn everyone_holds_a_session_older_than_the_rule_until_the_factor_is_on() {
    let f = Fixture::new().await;
    let older = f.sign_in_with_password(EMAIL).await.unwrap();
    let before = must_set_up(&f, &older).await;
    set_rule(&f, (TENANT, TwoFactorRule::Everyone)).await.unwrap();
    let after = must_set_up(&f, &older).await;
    let required = is_required(&f, f.user).await;
    let on = f.turn_on_two_factor(&key()).await;
    let once_on = must_set_up(&f, &on.session).await;
    let still_required = is_required(&f, f.user).await;
    f.finish().await;

    assert!(!before);
    assert!(after, "the rule holds for a session that began before it");
    assert!(required);
    assert!(!once_on, "with the factor on the session may do anything again");
    assert!(still_required, "and the factor stays required");
}

#[tokio::test]
async fn administrators_covers_a_system_manager_and_not_a_plain_user() {
    let f = Fixture::new().await;
    let manager = f.add_user(OTHER_EMAIL).await;
    make_system_manager(&f.db.pool, manager).await;
    set_rule(&f, (TENANT, TwoFactorRule::Administrators)).await.unwrap();
    let plain = f.sign_in_with_password(EMAIL).await.unwrap();
    let theirs = f.sign_in_with_password(OTHER_EMAIL).await.unwrap();
    let plain_held = must_set_up(&f, &plain).await;
    let manager_held =
        f.app.authenticate_session(HERE, theirs.access_token.expose()).await.unwrap();
    let plain_required = is_required(&f, f.user).await;
    let manager_required = is_required(&f, manager).await;
    f.finish().await;

    assert!(!plain_held);
    assert!(!plain_required);
    assert!(manager_held.must_set_up_second_factor);
    assert_eq!(manager_held.principal.user_id, manager);
    assert!(manager_required);
}

#[tokio::test]
async fn someone_who_signs_in_only_through_the_provider_is_not_covered() {
    let f = Fixture::with_open_link().await;
    let through_provider = f.sign_in_as(&identity(SUBJECT, Some(EMAIL))).await.unwrap();
    // The other user keeps a password, as the tenant's local administrator.
    let admin = f.add_user(OTHER_EMAIL).await;
    f.add_local_admin(admin).await;
    assert!(f.set_passwords(false).await.unwrap());
    set_rule(&f, (TENANT, TwoFactorRule::Everyone)).await.unwrap();
    let held = must_set_up(&f, &through_provider).await;
    let required = is_required(&f, f.user).await;
    let admin_required = is_required(&f, admin).await;
    f.finish().await;

    assert!(!held, "no code is ever asked of them, so the rule asks none either");
    assert!(!required);
    assert!(admin_required, "a local administrator signs in with a password");
}

#[tokio::test]
async fn turning_it_off_is_refused_while_required_and_spends_no_code() {
    let f = Fixture::new().await;
    let key = key();
    let on = f.turn_on_two_factor(&key).await;
    set_rule(&f, (TENANT, TwoFactorRule::Everyone)).await.unwrap();
    let code = f.code_at(&on.secret, 0);
    let refused = f.app.disable_two_factor(f.use_two_factor(&on.session, &code, Some(&key))).await;
    let still_on = f.two_factor_status().await.is_on;
    set_rule(&f, (TENANT, TwoFactorRule::Nobody)).await.unwrap();
    let turned_off =
        f.app.disable_two_factor(f.use_two_factor(&on.session, &code, Some(&key))).await;
    let status = f.two_factor_status().await;
    f.finish().await;

    assert!(matches!(refused, Err(AuthError::TwoFactorRequiredByTenant)), "{refused:?}");
    assert!(still_on);
    assert!(turned_off.is_ok(), "the same code still works: the refusal spent none");
    assert!(!status.is_on);
    assert!(!status.is_required);
}

#[tokio::test]
async fn one_tenants_rule_leaves_another_tenants_users_alone() {
    let f = Fixture::new().await;
    add_other_tenant(&f.db).await;
    set_rule(&f, (OTHER_TENANT, TwoFactorRule::Everyone)).await.unwrap();
    let session = f.sign_in_with_password(EMAIL).await.unwrap();
    let held = must_set_up(&f, &session).await;
    let ours = rule_of(&f, TENANT).await;
    let theirs = rule_of(&f, OTHER_TENANT).await;
    f.finish().await;

    assert!(!held);
    assert_eq!(ours, TwoFactorRule::Nobody);
    assert_eq!(theirs, TwoFactorRule::Everyone);
}
