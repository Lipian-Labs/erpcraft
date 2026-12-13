-- SPDX-License-Identifier: AGPL-3.0-only
-- A stored idempotent response keeps its `ETag` (#72), so a replayed write answers with the
-- record's version as the first answer did. Written new.
--
-- erpcraft-server sends a record's version in the `ETag` header of every answer that carries
-- the record (`erpcraft_api::RecordVersion`), a create's, a replace's and an update's among them.
-- A retry with the same idempotency key gets the stored response instead of running again, and
-- until now that kept the status, the body (`data`) and `Location` only: the replay would come
-- without the version the client needs for its next write.
--
-- - `api_idempotency_keys.response_etag`: the strong entity tag sent (`"1765612345678901"`), or
--   NULL when the response had none (a `204`, an attachment, every row stored before this
--   migration, whose replays go on without an `ETag`, as they were first answered). Nullable
--   with no default, so adding it rewrites no row and takes the table's lock only for a moment.
--   The application role reads it through its table-level `SELECT`.
-- - `api_save_idempotency_response(tenant, app_user, idem_key, reply_status, reply_body,
--   reply_location, reply_etag)`: the save of
--   `20261219090000_api_idempotency_key_functions.sql` with the tag as a seventh argument, the
--   same rules (a response only on a row that has none, and only with a status), the same
--   SECURITY DEFINER owner, pinned search path and grants. The six-argument function stays, for
--   a server built before this migration while both run during an upgrade; it stores no tag.
-- - `api_claim_idempotency_key`: replaced with the same signature and body, except that taking
--   an expired row over clears `response_etag` with the rest of the response. `CREATE OR
--   REPLACE` keeps its owner and grants but resets its other properties, so its search path is
--   pinned again below.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);

SET LOCAL ROLE erpcraft_owner;

ALTER TABLE api_idempotency_keys ADD COLUMN response_etag text;

-- As before, and an expired row taken over loses its stored tag too.
CREATE OR REPLACE FUNCTION api_claim_idempotency_key(
    tenant bigint, app_user bigint, idem_key text, hash bytea, lifetime_secs bigint)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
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

-- Puts a response, with its `ETag`, on `idem_key`'s row of `tenant`'s user `app_user` if the
-- row has none yet; true when it did.
CREATE FUNCTION api_save_idempotency_response(
    tenant bigint, app_user bigint, idem_key text, reply_status smallint, reply_body text,
    reply_location text, reply_etag text)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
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

DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_claim_idempotency_key(bigint, bigint, text, bytea, bigint) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_save_idempotency_response(bigint, bigint, text, smallint, text, text, text) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

REVOKE ALL ON FUNCTION
    api_save_idempotency_response(bigint, bigint, text, smallint, text, text, text)
    FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION
    api_save_idempotency_response(bigint, bigint, text, smallint, text, text, text)
    TO erpcraft_app;

-- The new column must not have handed the role any write: it still writes only through the
-- functions.
DO $$
BEGIN
    IF has_table_privilege('erpcraft_app', 'api_idempotency_keys', 'INSERT, UPDATE, DELETE, TRUNCATE')
       OR has_any_column_privilege('erpcraft_app', 'api_idempotency_keys', 'INSERT, UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may still write api_idempotency_keys directly';
    END IF;
END
$$;

RESET ROLE;
