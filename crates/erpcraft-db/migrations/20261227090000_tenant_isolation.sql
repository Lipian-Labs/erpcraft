-- SPDX-License-Identifier: AGPL-3.0-only
-- Tenant isolation in Postgres (#21): row-level security on every per-tenant table, with the
-- tenant a transaction acts for in a setting. Written new. The server's `WHERE tenant_id = ...`
-- all stays; this is the second line behind it (`docs/plan.md`, "Tenant isolation").
--
-- - The setting: `erpcraft.tenant_id`, the tenant's id as text, set for one transaction with
--   `SELECT set_config('erpcraft.tenant_id', $1::bigint::text, true)` (after any
--   `SET TRANSACTION`, as `set_config` is a query). Never set for the session in server code: a
--   pooled connection would carry it to the next request. Unset, or empty (what Postgres leaves
--   behind once a transaction that set it has ended), means no tenant.
-- - `current_tenant_id()`: the setting as a `bigint`, NULL for no tenant. Plain SQL, `STABLE`,
--   with no `SET` clause and not `SECURITY DEFINER`, so the planner inlines it into the policies
--   and the indexes that lead with `tenant_id` stay usable.
-- - `tenant_isolation`, one policy per table for every command and every role: a row is visible
--   and writable only when its `tenant_id` (in `tenants`, its `id`) is the setting. With no
--   tenant nothing is visible or writable (fail closed). Postgres answers a row of another tenant
--   as it answers a row that does not exist: a `SELECT` leaves it out, an `UPDATE` or `DELETE`
--   touches no row, and an `INSERT`, or an `UPDATE` that would move a row to another tenant, is
--   refused with `42501`.
-- - Not `FORCE ROW LEVEL SECURITY`, on purpose: the tables' owner, `erpcraft_owner`, is exempt.
--   The migrations, `erpcraft-admin` acting as the owner, the `SECURITY DEFINER` functions below
--   and the triggers' own functions all run as the owner and keep working across tenants as
--   before; foreign key checks bypass row-level security whatever the setting. Only
--   `erpcraft_app` and any other role is held to the tenant.
-- - What it protects from: a query that forgets its tenant, or names the wrong one. What it does
--   not: a session that can run any SQL it likes as `erpcraft_app` can set the setting itself.
--   A unique key still says that a value is taken in another tenant, as it did before; no key of
--   ours spans tenants but `tenants.name`, which the application only reads.
-- - The `SECURITY DEFINER` functions the application may call run as the owner, so they bypass
--   the policies. Each one that takes a tenant now calls `require_tenant(<tenant>)` first, which
--   raises `42501` unless the transaction acts for exactly that tenant:
--   `numbering_series_next`, `user_password_hash`, `user_set_password_hash`,
--   `api_claim_idempotency_key`, `api_save_idempotency_response` (both of them) and
--   `lock_sign_in_provider`. They are replaced with the same signatures and bodies, the guard put
--   first; `CREATE OR REPLACE` keeps the owner and grants but resets the search path, so it is
--   pinned again below. The guard holds for every caller, the owner too, so `erpcraft-admin`
--   sets the tenant before it calls one.
-- - The few places that work across tenants get functions of their own, `SECURITY DEFINER`,
--   executable by the application role. All but `tenant_id_by_name` call `require_no_tenant()`
--   first, so a request's transaction, which acts for a tenant, can never use them:
--   - `tenant_id_by_name(tenant_name)`: the tenant's id, NULL when there is none. The server needs
--     it before it knows the tenant; it says no more than whether a name is taken.
--   - `change_feed_frontier()`, `change_feed_released(after_txid, after_id, max_rows)` and
--     `change_feed_any_after(after_txid, after_id)`: the change feed's three reads of the audit
--     log for every tenant (`20261217090000_change_feed.sql`). Each reads the horizon and the rows
--     in one statement, so with one snapshot, as erpcraft-server's own queries did.
--   - `attachment_sweep_next(max_rows)`: the oldest entries of `attachment_sweep_queue`, for
--     erpcraft-files' sweep, which then works on each entry for its tenant.
--   - `directory_delete_unfinished_sign_ins(batch_size)`: the server's clean-up of directory
--     sign-ins that began over two minutes ago, at least 1 and at most 10,000 rows a call, as
--     `api_delete_expired_idempotency_keys` takes them.
--   `api_delete_expired_idempotency_keys` and `api_delete_old_rate_limit_windows` stay as they
--   are: clean-up that removes only what has expired, of every tenant, with or without a tenant
--   set.
-- - Tables with no tenant get no policy: `iso_currencies`, `iso_countries`, `permission_defaults`,
--   `api_rate_limits`, `ledger_balance_pending` and sqlx's `_sqlx_migrations`.
-- - The cost: a request that was a single statement now also sets the tenant, so it runs in a
--   transaction, a few round trips more.
-- - Record types created later get the same policy from erpcraft-meta's generator
--   (`erpcraft_meta::CURRENT_TENANT_FUNCTION`), so nobody has to remember it.
--
-- Existing rows: none is rewritten. Enabling row-level security and adding a policy change the
-- catalogue only.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

-- The tenant the current transaction acts for, or NULL when it acts for none.
CREATE FUNCTION current_tenant_id() RETURNS bigint
    LANGUAGE sql
    STABLE
    PARALLEL SAFE
    AS $$
        SELECT nullif(pg_catalog.current_setting('erpcraft.tenant_id', true), '')::bigint
    $$;

-- Raises 42501 unless the current transaction acts for tenant `for_tenant`.
CREATE FUNCTION require_tenant(for_tenant bigint) RETURNS void
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF current_tenant_id() IS NULL OR for_tenant IS DISTINCT FROM current_tenant_id() THEN
            RAISE EXCEPTION 'this transaction does not act for tenant %', for_tenant
                USING ERRCODE = 'insufficient_privilege',
                      HINT = 'Set erpcraft.tenant_id for the transaction first.';
        END IF;
    END
    $$;

-- Raises 42501 when the current transaction acts for a tenant.
CREATE FUNCTION require_no_tenant() RETURNS void
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF current_tenant_id() IS NOT NULL THEN
            RAISE EXCEPTION 'this works across tenants, and this transaction acts for one'
                USING ERRCODE = 'insufficient_privilege';
        END IF;
    END
    $$;

-- The policies: every table with a tenant, and the tenants themselves.
ALTER TABLE tenants ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tenants
    USING ("id" = current_tenant_id()) WITH CHECK ("id" = current_tenant_id());

DO $$
DECLARE
    per_tenant text;
BEGIN
    FOREACH per_tenant IN ARRAY ARRAY[
        'ledger_journals', 'ledger_postings',
        'currency', 'company', 'tenant_settings', 'numbering_series',
        'user', 'user_passwords', 'user_sessions', 'refresh_tokens', 'access_tokens', 'api_keys',
        'sign_in_attempts', 'country', 'role', 'user__roles', 'user_permission', 'permission_rule',
        'audit_log', 'attachment', 'attachment_sweep_queue', 'api_idempotency_keys',
        'security_events', 'agent_keys', 'sign_in_providers', 'local_administrators',
        'provider_links', 'provider_link_windows', 'provider_sign_ins', 'provider_sign_in_codes',
        'sign_in_directories', 'directory_sign_ins'
    ] LOOP
        EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY',
                       current_schema(), per_tenant);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I.%I '
            'USING ("tenant_id" = current_tenant_id()) '
            'WITH CHECK ("tenant_id" = current_tenant_id())',
            current_schema(), per_tenant);
    END LOOP;
END
$$;

-- The functions that take a tenant, as their newest migrations made them, with the guard first.

-- 20261213090000_numbering_series.sql
CREATE OR REPLACE FUNCTION numbering_series_next(
        tenant bigint, series_pattern text, series_prefix text)
    RETURNS bigint
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(tenant);
        INSERT INTO numbering_series AS s (tenant_id, series, prefix, current)
        VALUES (tenant, series_pattern, series_prefix, 1)
        ON CONFLICT (tenant_id, series, prefix)
        DO UPDATE SET current = s.current + 1
        RETURNING s.current
    $$;

-- 20261213100000_users_and_sign_in.sql
CREATE OR REPLACE FUNCTION user_password_hash(for_tenant bigint, for_user bigint) RETURNS text
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(for_tenant);
        SELECT p.password_hash
          FROM user_passwords AS p
         WHERE p.tenant_id = for_tenant AND p.user_id = for_user
    $$;

-- 20261213100000_users_and_sign_in.sql
CREATE OR REPLACE FUNCTION user_set_password_hash(
        for_tenant bigint, for_user bigint, new_hash text, changed timestamptz) RETURNS void
    LANGUAGE sql
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(for_tenant);
        INSERT INTO user_passwords (tenant_id, user_id, password_hash, changed_at)
        VALUES (for_tenant, for_user, new_hash, changed)
        ON CONFLICT (tenant_id, user_id)
        DO UPDATE SET password_hash = EXCLUDED.password_hash, changed_at = EXCLUDED.changed_at
    $$;

-- 20261222090000_api_idempotency_response_etag.sql
CREATE OR REPLACE FUNCTION api_claim_idempotency_key(
    tenant bigint, app_user bigint, idem_key text, hash bytea, lifetime_secs bigint)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(tenant);
        WITH claimed AS (
            INSERT INTO api_idempotency_keys AS k
                (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at)
            VALUES (tenant, app_user, idem_key, hash, now(),
                    now() + least(greatest(lifetime_secs, 3600), 604800) * interval '1 second')
            ON CONFLICT (tenant_id, user_id, idempotency_key) DO UPDATE
               SET request_hash = EXCLUDED.request_hash,
                   created_at = EXCLUDED.created_at,
                   expires_at = EXCLUDED.expires_at,
                   response_status = NULL,
                   response_body = NULL,
                   response_location = NULL,
                   response_etag = NULL
             WHERE k.expires_at <= now()
            RETURNING 1
        )
        SELECT EXISTS (SELECT 1 FROM claimed)
    $$;

-- 20261219090000_api_idempotency_key_functions.sql
CREATE OR REPLACE FUNCTION api_save_idempotency_response(
    tenant bigint, app_user bigint, idem_key text, reply_status smallint, reply_body text,
    reply_location text)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(tenant);
        WITH saved AS (
            UPDATE api_idempotency_keys
               SET response_status = reply_status,
                   response_body = reply_body,
                   response_location = reply_location
             WHERE tenant_id = tenant
               AND user_id = app_user
               AND idempotency_key = idem_key
               AND response_status IS NULL
               AND reply_status IS NOT NULL
            RETURNING 1
        )
        SELECT EXISTS (SELECT 1 FROM saved)
    $$;

-- 20261222090000_api_idempotency_response_etag.sql
CREATE OR REPLACE FUNCTION api_save_idempotency_response(
    tenant bigint, app_user bigint, idem_key text, reply_status smallint, reply_body text,
    reply_location text, reply_etag text)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(tenant);
        WITH saved AS (
            UPDATE api_idempotency_keys
               SET response_status = reply_status,
                   response_body = reply_body,
                   response_location = reply_location,
                   response_etag = reply_etag
             WHERE tenant_id = tenant
               AND user_id = app_user
               AND idempotency_key = idem_key
               AND response_status IS NULL
               AND reply_status IS NOT NULL
            RETURNING 1
        )
        SELECT EXISTS (SELECT 1 FROM saved)
    $$;

-- 20261225090000_sign_in_providers.sql
CREATE OR REPLACE FUNCTION lock_sign_in_provider(for_tenant bigint)
    RETURNS TABLE (issuer text, password_sign_in boolean)
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_tenant(for_tenant);
        SELECT t.id FROM tenants AS t WHERE t.id = for_tenant FOR SHARE;
        SELECT p.issuer::text, p.password_sign_in
          FROM sign_in_providers AS p
         WHERE p.tenant_id = for_tenant
           FOR SHARE
    $$;

-- The functions that work across tenants (see the head of this file).

-- The id of the tenant named `tenant_name`, or NULL when there is none.
CREATE FUNCTION tenant_id_by_name(tenant_name text) RETURNS bigint
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT t.id FROM tenants AS t WHERE t.name = tenant_name
    $$;

-- The change feed's newest released position: no row while none is released.
CREATE FUNCTION change_feed_frontier() RETURNS TABLE (txid bigint, id bigint)
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin)
        SELECT a.txid::text::bigint, a.id
          FROM audit_log AS a
         WHERE a.txid < (SELECT h.xmin FROM horizon AS h)
         ORDER BY a.txid DESC, a.id DESC
         LIMIT 1
    $$;

-- At most `max_rows` released rows of every tenant after the position
-- (`after_txid`, `after_id`), in position order.
CREATE FUNCTION change_feed_released(after_txid bigint, after_id bigint, max_rows bigint)
    RETURNS TABLE (txid bigint, id bigint, tenant_id bigint, record_type text, record_id bigint,
                   operation text, recorded_at_micros bigint, changes text)
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        WITH horizon AS MATERIALIZED (SELECT pg_snapshot_xmin(pg_current_snapshot()) AS xmin)
        SELECT a.txid::text::bigint, a.id, a.tenant_id, a.record_type::text, a.record_id,
               a.operation::text, (extract(epoch FROM a.recorded_at) * 1000000)::bigint,
               a.changes::text
          FROM audit_log AS a
         WHERE a.txid < (SELECT h.xmin FROM horizon AS h)
           AND (a.txid, a.id) > (after_txid::text::xid8, after_id)
         ORDER BY a.txid, a.id
         LIMIT max_rows
    $$;

-- Whether any committed row of any tenant lies after the position, released or not.
CREATE FUNCTION change_feed_any_after(after_txid bigint, after_id bigint) RETURNS boolean
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        SELECT EXISTS (SELECT 1 FROM audit_log AS a
                        WHERE (a.txid, a.id) > (after_txid::text::xid8, after_id))
    $$;

-- The `max_rows` oldest entries of the attachment sweep's queue, of every tenant.
CREATE FUNCTION attachment_sweep_next(max_rows bigint)
    RETURNS TABLE (tenant_id bigint, sha256 text)
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        SELECT q.tenant_id, q.sha256::text
          FROM attachment_sweep_queue AS q
         ORDER BY q.queued_at
         LIMIT max_rows
    $$;

-- Deletes up to `batch_size` (at least 1, at most 10,000) directory sign-ins of every tenant
-- that began over two minutes ago, and so count no more.
CREATE FUNCTION directory_delete_unfinished_sign_ins(batch_size integer) RETURNS void
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        DELETE FROM directory_sign_ins AS d
         WHERE (d.tenant_id, d.id) IN (
               SELECT o.tenant_id, o.id
                 FROM directory_sign_ins AS o
                WHERE o.started_at < now() - interval '2 minutes'
                LIMIT least(greatest(batch_size, 1), 10000))
    $$;

-- Every function of this migration runs with its search path pinned to pg_catalog, this schema,
-- then pg_temp last, so no session's objects can stand in for these tables
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why). All but
-- `current_tenant_id`, which a `SET` clause would keep out of the policies' plans: it names
-- `pg_catalog.current_setting` and nothing else.
DO $$
DECLARE
    signature text;
BEGIN
    FOREACH signature IN ARRAY ARRAY[
        'require_tenant(bigint)',
        'require_no_tenant()',
        'numbering_series_next(bigint, text, text)',
        'user_password_hash(bigint, bigint)',
        'user_set_password_hash(bigint, bigint, text, timestamptz)',
        'api_claim_idempotency_key(bigint, bigint, text, bytea, bigint)',
        'api_save_idempotency_response(bigint, bigint, text, smallint, text, text)',
        'api_save_idempotency_response(bigint, bigint, text, smallint, text, text, text)',
        'lock_sign_in_provider(bigint)',
        'tenant_id_by_name(text)',
        'change_feed_frontier()',
        'change_feed_released(bigint, bigint, bigint)',
        'change_feed_any_after(bigint, bigint)',
        'attachment_sweep_next(bigint)',
        'directory_delete_unfinished_sign_ins(integer)'
    ] LOOP
        EXECUTE format(
            'ALTER FUNCTION %1$I.%2$s SET search_path = pg_catalog, %1$I, pg_temp',
            current_schema(), signature);
    END LOOP;
END
$$;

-- The policies call `current_tenant_id` as whoever queries, so the application role needs it.
-- The guards are called only by the owner's functions.
REVOKE ALL ON FUNCTION current_tenant_id(), require_tenant(bigint), require_no_tenant(),
    tenant_id_by_name(text), change_feed_frontier(), change_feed_released(bigint, bigint, bigint),
    change_feed_any_after(bigint, bigint), attachment_sweep_next(bigint),
    directory_delete_unfinished_sign_ins(integer)
    FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION current_tenant_id(), tenant_id_by_name(text), change_feed_frontier(),
    change_feed_released(bigint, bigint, bigint), change_feed_any_after(bigint, bigint),
    attachment_sweep_next(bigint), directory_delete_unfinished_sign_ins(integer)
    TO erpcraft_app;

-- Every table with a tenant has the one policy, and so do the tenants; none forces it on the
-- owner. Every `SECURITY DEFINER` function the application may execute is guarded, or is one of
-- the cross-tenant ones, and has its search path pinned.
DO $$
DECLARE
    here oid := (SELECT n.oid FROM pg_namespace AS n WHERE n.nspname = current_schema());
    missing text;
    unguarded text;
BEGIN
    SELECT string_agg(c.relname, ', ' ORDER BY c.relname) INTO missing
      FROM pg_class AS c
     WHERE c.relnamespace = here
       AND c.relkind IN ('r', 'p')
       AND (c.relname = 'tenants'
            OR EXISTS (SELECT FROM pg_attribute AS a
                        WHERE a.attrelid = c.oid AND a.attname = 'tenant_id'
                          AND a.attnum > 0 AND NOT a.attisdropped))
       AND (NOT c.relrowsecurity OR c.relforcerowsecurity
            OR (SELECT count(*) FROM pg_policy AS p WHERE p.polrelid = c.oid) <> 1
            OR NOT EXISTS (SELECT FROM pg_policy AS p
                            WHERE p.polrelid = c.oid AND p.polname = 'tenant_isolation'
                              AND p.polcmd = '*' AND p.polpermissive
                              AND p.polroles = ARRAY[0::oid]));
    IF missing IS NOT NULL THEN
        RAISE EXCEPTION 'tables without the tenant_isolation policy alone: %', missing;
    END IF;

    SELECT string_agg(f.oid::regprocedure::text, ', ' ORDER BY f.oid::regprocedure::text)
      INTO unguarded
      FROM pg_proc AS f
     WHERE f.pronamespace = here
       AND f.prosecdef
       AND f.prorettype <> 'trigger'::regtype
       AND has_function_privilege('erpcraft_app', f.oid, 'EXECUTE')
       AND (NOT (f.prosrc ~ 'require_(no_)?tenant\('
                 OR f.proname IN ('tenant_id_by_name', 'api_delete_expired_idempotency_keys',
                                  'api_delete_old_rate_limit_windows'))
            OR NOT EXISTS (SELECT FROM unnest(f.proconfig) AS setting
                            WHERE setting LIKE 'search\_path=pg\_catalog, %, pg\_temp'));
    IF unguarded IS NOT NULL THEN
        RAISE EXCEPTION 'SECURITY DEFINER functions the application may call without a guard: %',
            unguarded;
    END IF;
END
$$;

RESET ROLE;
