// SPDX-License-Identifier: AGPL-3.0-only
//! For `tenant_isolation`: rows of one tenant in every per-tenant table, and the `SECURITY
//! DEFINER` functions the application role may call, each with a call to try it with.
//!
//! The lists are written out on purpose. A new per-tenant table the application may read fails
//! the visibility test until it is seeded here; a new `SECURITY DEFINER` function the application
//! may call fails the catalogue test until someone decides whether it takes the tenant guard
//! (`require_tenant`) or works across tenants (`require_no_tenant`), and lists it below.
// Each test binary compiles this module and uses only part of it.
#![allow(dead_code)]

use sqlx::{AssertSqlSafe, PgPool};

/// The per-tenant tables [`seed`] gives rows, sorted, with the column that holds their tenant.
pub const SEEDED: [(&str, &str); 35] = [
    ("access_tokens", "tenant_id"),
    ("agent_keys", "tenant_id"),
    ("api_idempotency_keys", "tenant_id"),
    ("api_keys", "tenant_id"),
    ("attachment", "tenant_id"),
    ("attachment_sweep_queue", "tenant_id"),
    ("audit_log", "tenant_id"),
    ("company", "tenant_id"),
    ("country", "tenant_id"),
    ("currency", "tenant_id"),
    ("directory_sign_ins", "tenant_id"),
    ("ledger_journals", "tenant_id"),
    ("ledger_postings", "tenant_id"),
    ("local_administrators", "tenant_id"),
    ("numbering_series", "tenant_id"),
    ("permission_rule", "tenant_id"),
    ("provider_link_windows", "tenant_id"),
    ("provider_links", "tenant_id"),
    ("provider_sign_in_codes", "tenant_id"),
    ("provider_sign_ins", "tenant_id"),
    ("refresh_tokens", "tenant_id"),
    ("role", "tenant_id"),
    ("security_events", "tenant_id"),
    ("sign_in_attempts", "tenant_id"),
    ("sign_in_directories", "tenant_id"),
    ("sign_in_providers", "tenant_id"),
    ("tenant_settings", "tenant_id"),
    ("tenants", "id"),
    ("two_factor_recovery_codes", "tenant_id"),
    ("two_factor_secrets", "tenant_id"),
    ("user", "tenant_id"),
    ("user__roles", "tenant_id"),
    ("user_passwords", "tenant_id"),
    ("user_permission", "tenant_id"),
    ("user_sessions", "tenant_id"),
];

/// The tables with no tenant, which carry no policy: ISO facts, the record types' default rules,
/// the rate limiter's counters, the ledger trigger's own marks and sqlx's record of migrations.
pub const TENANTLESS: [&str; 6] = [
    "_sqlx_migrations",
    "api_rate_limits",
    "iso_countries",
    "iso_currencies",
    "ledger_balance_pending",
    "permission_defaults",
];

/// A `SECURITY DEFINER` function that takes a tenant and refuses any other: its signature as
/// `regprocedure` prints it, and a call with the tenant as `$1`.
pub struct Guarded {
    pub signature: &'static str,
    pub call: &'static str,
}

/// Every guarded function, sorted by signature. A call for the right tenant may still fail on
/// the made-up user it names (0), but never with the guard's `42501`.
pub const GUARDED: [Guarded; 7] = [
    Guarded {
        signature: "api_claim_idempotency_key(bigint,bigint,text,bytea,bigint)",
        call: "SELECT api_claim_idempotency_key($1, 0, 'k', sha256('r'::bytea), 3600)",
    },
    Guarded {
        signature: "api_save_idempotency_response(bigint,bigint,text,smallint,text,text)",
        call: "SELECT api_save_idempotency_response($1, 0, 'k', 200::smallint, '{}', NULL)",
    },
    Guarded {
        signature: "api_save_idempotency_response(bigint,bigint,text,smallint,text,text,text)",
        call: "SELECT api_save_idempotency_response($1, 0, 'k', 200::smallint, '{}', NULL, NULL)",
    },
    Guarded {
        signature: "lock_sign_in_provider(bigint)",
        call: "SELECT * FROM lock_sign_in_provider($1)",
    },
    Guarded {
        signature: "numbering_series_next(bigint,text,text)",
        call: "SELECT numbering_series_next($1, 'GUARD-.####', 'GUARD-')",
    },
    Guarded {
        signature: "user_password_hash(bigint,bigint)",
        call: "SELECT user_password_hash($1, 0)",
    },
    Guarded {
        signature: "user_set_password_hash(bigint,bigint,text,timestamp with time zone)",
        call: "SELECT user_set_password_hash($1, 0, '$argon2id$v=19$m=19456,t=2,p=1$eA$eA', now())",
    },
];

/// A `SECURITY DEFINER` function that works across tenants: its signature, a call with no
/// parameters, and whether it refuses while the transaction acts for a tenant.
pub struct CrossTenant {
    pub signature: &'static str,
    pub call: &'static str,
    pub refuses_a_tenant: bool,
}

/// Every cross-tenant function, sorted by signature. The two API clean-ups only remove what has
/// expired, of every tenant, and refuse nothing (`20261218090000_api_cleanup_functions.sql`);
/// `tenant_id_by_name` is what the server calls before it knows the tenant.
pub const CROSS_TENANT: [CrossTenant; 9] = [
    CrossTenant {
        signature: "api_delete_expired_idempotency_keys(integer)",
        call: "SELECT api_delete_expired_idempotency_keys(100)",
        refuses_a_tenant: false,
    },
    CrossTenant {
        signature: "api_delete_old_rate_limit_windows(integer,bigint)",
        call: "SELECT api_delete_old_rate_limit_windows(100, 660)",
        refuses_a_tenant: false,
    },
    CrossTenant {
        signature: "attachment_sweep_mark_tried(bigint,text)",
        call: "SELECT attachment_sweep_mark_tried(1, repeat('0', 64))",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "attachment_sweep_next(bigint)",
        call: "SELECT * FROM attachment_sweep_next(100)",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "change_feed_any_after(bigint,bigint)",
        call: "SELECT change_feed_any_after(0, 0)",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "change_feed_frontier()",
        call: "SELECT * FROM change_feed_frontier()",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "change_feed_released(bigint,bigint,bigint)",
        call: "SELECT * FROM change_feed_released(0, 0, 100)",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "directory_delete_unfinished_sign_ins(integer)",
        call: "SELECT directory_delete_unfinished_sign_ins(100)",
        refuses_a_tenant: true,
    },
    CrossTenant {
        signature: "tenant_id_by_name(text)",
        call: "SELECT tenant_id_by_name('Other')",
        refuses_a_tenant: false,
    },
];

/// The content digest of the seeded attachment, and of the seeded sweep entry.
pub const ATTACHED_DIGEST: &str =
    "5eed00000000000000000000000000000000000000000000000000000000000a";
pub const QUEUED_DIGEST: &str = "5eed00000000000000000000000000000000000000000000000000000000000b";

/// The seeded user's email, and its name.
const SEED_EMAIL: &str = "seed@example.com";

/// A client's challenge or state: 43 characters of base64url.
const CHALLENGE: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

/// The issuer of the seeded directory provider.
const ISSUER: &str = "ldap:dc=example,dc=com";

/// Gives `tenant` rows in every table of [`SEEDED`] that its creation leaves empty, as the
/// superuser (who bypasses row-level security), in one transaction: a company, a user with a
/// password, a session and its tokens, keys and attempts, a role and a user permission, a
/// counter, a balanced journal, an audit row and a security event, an attachment and a sweep
/// entry, an idempotency key, a directory provider with its directory, a local administrator,
/// a link and its window, a sign-in and a code under way, two directory sign-ins under way, one
/// of them begun five minutes ago, and a confirmed second factor with one recovery code (after the
/// session, which the second factor would otherwise refuse).
pub async fn seed(pool: &PgPool, tenant: i64) {
    sqlx::raw_sql(AssertSqlSafe(seed_sql(tenant)))
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("seed tenant {tenant}: {error}"));
}

/// The SQL of [`seed`]; `tenant` is an integer, so it is safe to splice.
fn seed_sql(tenant: i64) -> String {
    let refs = Refs::of(tenant);
    [people_sql(&refs), books_sql(&refs), sign_in_sql(&refs)].join(" ")
}

/// The rows the seed refers to again, as subqueries for one tenant.
struct Refs {
    tenant: i64,
    company: String,
    user: String,
}

impl Refs {
    fn of(tenant: i64) -> Self {
        Self {
            tenant,
            company: format!(
                "(SELECT id FROM company WHERE tenant_id = {tenant} AND name = 'Seed Co')"
            ),
            user: format!(
                "(SELECT id FROM \"user\" WHERE tenant_id = {tenant} AND email = '{SEED_EMAIL}')"
            ),
        }
    }
}

/// A company, a user with a password, a session and its tokens, keys, an attempt, a role and a
/// user permission.
fn people_sql(refs: &Refs) -> String {
    let Refs { tenant: t, company, user } = refs;
    let session = format!("(SELECT max(id) FROM user_sessions WHERE tenant_id = {t})");
    format!(
        "INSERT INTO company (tenant_id, name, company_name, abbr, country, default_currency) \
           VALUES ({t}, 'Seed Co', 'Seed Co', 'SC', \
                   (SELECT id FROM country WHERE tenant_id = {t} AND code = 'US'), \
                   (SELECT id FROM currency WHERE tenant_id = {t} AND code = 'USD')); \
         INSERT INTO \"user\" (tenant_id, name, email, full_name, user_type) \
           VALUES ({t}, '{SEED_EMAIL}', '{SEED_EMAIL}', 'Seed User', 'Staff'); \
         INSERT INTO user_passwords (tenant_id, user_id, password_hash, changed_at) \
           VALUES ({t}, {user}, '$argon2id$v=19$m=19456,t=2,p=1$c2VlZA$c2VlZA', now()); \
         INSERT INTO user_sessions (tenant_id, user_id, client_address, created_at, expires_at) \
           VALUES ({t}, {user}, '127.0.0.1', now(), now() + interval '1 hour'); \
         INSERT INTO refresh_tokens (tenant_id, token_hash, session_id, created_at, expires_at) \
           VALUES ({t}, sha256('refresh'::bytea), {session}, now(), now() + interval '1 day'); \
         INSERT INTO access_tokens (tenant_id, token_hash, session_id, created_at, expires_at) \
           VALUES ({t}, sha256('access'::bytea), {session}, now(), now() + interval '1 hour'); \
         INSERT INTO api_keys (tenant_id, user_id, label, key_hash, created_at) \
           VALUES ({t}, {user}, 'seed', sha256('api key'::bytea), now()); \
         INSERT INTO agent_keys (tenant_id, user_id, label, key_hash, created_at) \
           VALUES ({t}, {user}, 'seed', sha256('agent key'::bytea), now()); \
         INSERT INTO sign_in_attempts (tenant_id, attempted_at, email, client_address, outcome) \
           VALUES ({t}, now(), '{SEED_EMAIL}', '127.0.0.1', 'failed'); \
         INSERT INTO user__roles (tenant_id, parent, idx, \"role\") \
           VALUES ({t}, {user}, 1, \
                   (SELECT id FROM \"role\" WHERE tenant_id = {t} AND role_name = 'All')); \
         INSERT INTO user_permission (tenant_id, name, \"user\", allow, for_value) \
           VALUES ({t}, 'seed', {user}, 'company', {company});"
    )
}

/// A counter, a balanced journal, an audit row, a security event, an attachment and a sweep
/// entry, and an idempotency key.
fn books_sql(refs: &Refs) -> String {
    let Refs { tenant: t, company, user } = refs;
    let journal = format!("(SELECT max(id) FROM ledger_journals WHERE tenant_id = {t})");
    let storage = format!("tenants/{t}/sha256/5e/{ATTACHED_DIGEST}");
    format!(
        "INSERT INTO numbering_series (tenant_id, series, prefix, current) \
           VALUES ({t}, 'SEED-.####', 'SEED-', 1); \
         INSERT INTO ledger_journals (tenant_id, company_id) VALUES ({t}, {company}); \
         INSERT INTO ledger_postings \
             (tenant_id, company_id, journal_id, account_id, currency, amount) \
           VALUES ({t}, {company}, {journal}, 1, 840, 100), \
                  ({t}, {company}, {journal}, 2, 840, -100); \
         INSERT INTO audit_log (tenant_id, record_type, record_id, operation, user_id, changes) \
           VALUES ({t}, 'company', {company}, 'create', {user}, '{{}}'); \
         INSERT INTO security_events (tenant_id, event, user_id, actor_user_id) \
           VALUES ({t}, 'password_changed', {user}, {user}); \
         INSERT INTO attachment (tenant_id, name, file_name, file_size, content_type, sha256, \
             storage_key, attached_to_record_type, attached_to_id) \
           VALUES ({t}, 'seed.txt', 'seed.txt', 4, 'text/plain', '{ATTACHED_DIGEST}', \
                   '{storage}', 'company', {company}); \
         INSERT INTO attachment_sweep_queue (tenant_id, sha256) VALUES ({t}, '{QUEUED_DIGEST}'); \
         INSERT INTO api_idempotency_keys \
             (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at) \
           VALUES ({t}, {user}, 'seed', sha256('request'::bytea), now(), \
                   now() + interval '1 hour');"
    )
}

/// A directory provider with its directory, a local administrator, a link and its window, a
/// sign-in and a code under way, two directory sign-ins under way, one begun five minutes ago, and
/// a confirmed second factor with one recovery code.
fn sign_in_sql(refs: &Refs) -> String {
    let Refs { tenant: t, user, .. } = refs;
    format!(
        "INSERT INTO sign_in_providers (tenant_id, kind, issuer, secret_name, label) \
           VALUES ({t}, 'ldap', '{ISSUER}', 'directory', 'Directory'); \
         INSERT INTO sign_in_directories (tenant_id, kind, security, servers, base_dn, bind_dn) \
           VALUES ({t}, 'openldap', 'ldaps', ARRAY['ldap.example.com'], 'dc=example,dc=com', \
                   'cn=reader,dc=example,dc=com'); \
         INSERT INTO local_administrators (tenant_id, user_id, added_at) \
           VALUES ({t}, {user}, now()); \
         INSERT INTO provider_link_windows (tenant_id, user_id, opened_at, expires_at) \
           VALUES ({t}, {user}, now(), now() + interval '1 day'); \
         INSERT INTO provider_links (tenant_id, user_id, issuer, subject, linked_at) \
           VALUES ({t}, {user}, '{ISSUER}', 'seed-subject', now()); \
         INSERT INTO provider_sign_ins (tenant_id, state_hash, issuer, nonce, code_verifier, \
             client_challenge, client_state, return_port, created_at, expires_at) \
           VALUES ({t}, sha256('state'::bytea), '{ISSUER}', 'nonce', 'verifier', \
                   '{CHALLENGE}', '{CHALLENGE}', 8080, now(), now() + interval '5 minutes'); \
         INSERT INTO provider_sign_in_codes \
             (tenant_id, code_hash, user_id, client_challenge, created_at, expires_at) \
           VALUES ({t}, sha256('code'::bytea), {user}, '{CHALLENGE}', now(), \
                   now() + interval '30 seconds'); \
         INSERT INTO directory_sign_ins (tenant_id, user_name, client_address, started_at) \
           VALUES ({t}, 'seed', '127.0.0.1', now()), \
                  ({t}, 'stale', '127.0.0.1', now() - interval '5 minutes'); \
         INSERT INTO two_factor_secrets \
             (tenant_id, user_id, salt, key_id, created_at, confirmed_at, last_used_step) \
           VALUES ({t}, {user}, sha256('salt'::bytea), substr(sha256('key'::bytea), 1, 8), \
                   now(), now(), 1); \
         INSERT INTO two_factor_recovery_codes (tenant_id, user_id, code_hash, created_at) \
           VALUES ({t}, {user}, sha256('recovery code'::bytea), now());"
    )
}
