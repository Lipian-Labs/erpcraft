-- SPDX-License-Identifier: AGPL-3.0-only
-- erpcraft-server claims idempotency keys and stores their responses (#45) through two
-- functions, and the application role loses INSERT and UPDATE on `api_idempotency_keys`.
-- `20261216090000_api_idempotency_and_rate_limits.sql` let the role insert keys and update the
-- columns the server changes, because taking over an expired key rewrites its row; so SQL run as
-- that role (a stolen connection, an injection) could move a live key's `expires_at` into the
-- past, then delete it through `api_delete_expired_idempotency_keys`
-- (`20261218090000_api_cleanup_functions.sql`, whose header names this gap), or rewrite a stored
-- response so a retry replays something the server never sent. This migration closes that gap.
-- Written new.
--
-- - `api_claim_idempotency_key(tenant, app_user, idem_key, hash, lifetime_secs)` is the
--   server's old claim, one statement: insert the key's row, or take the row over only when its
--   stored `expires_at <= now()` (new hash, new times, the response cleared). `created_at` and
--   `expires_at` come from the database's `now()`, never from the caller, and the lifetime is
--   kept between 3,600 seconds (an hour) and 604,800 seconds (seven days), whatever is passed:
--   erpcraft-server's default is 24 hours (`DEFAULT_IDEMPOTENCY_LIFETIME`), and it keeps a
--   configured lifetime between the same `MIN_IDEMPOTENCY_LIFETIME` and
--   `MAX_IDEMPOTENCY_LIFETIME`, which a unit test there checks this file names. The floor
--   outlasts any retry of a write (a request times out after 30 s); the ceiling keeps the
--   role from claiming keys that never expire. Returns true when the caller now holds the key,
--   false when a live row was there (the server then reads it to replay or refuse).
--
--   Locking and serialization are those of the bare statement it replaces: the function runs in
--   the caller's transaction and snapshot, and `INSERT ... ON CONFLICT DO UPDATE` locks the
--   conflicting row whether or not its `WHERE` lets the update through. So a second request
--   with the same key waits on the first's row until the first ends; if the first committed,
--   the second's SERIALIZABLE statement fails with a serialization failure (40001), and its
--   retry from the start sees the committed row and replays it; if the first rolled back, the
--   second goes on as the first.
-- - `api_save_idempotency_response(tenant, app_user, idem_key, reply_status, reply_body,
--   reply_location)` puts a response on the key's row only while the row has none
--   (`response_status IS NULL`) and only with a status, so a stored response is never
--   overwritten. Returns whether a row was updated; erpcraft-server treats false as an internal
--   error.
--
--   It needs no token to tell "the row this transaction claimed" from "a row another
--   transaction claimed and has not answered yet": the primary key allows one row per key, and
--   the claim holds that row's lock (from its insert, or from its takeover's update) until its
--   transaction ends. While the claiming transaction is open, any other transaction's claim or
--   save on the key waits for it; once it commits, its response is on the row and every later
--   save finds `response_status` set; if it rolls back, its row is gone (an insert) or back to
--   the expired, answered row it took over. The server always claims and saves in one
--   transaction, so it never commits a claimed row without a response.
--
-- What the application role may do on `api_idempotency_keys` after this migration: SELECT (the
-- server reads a live key's row to replay it), and EXECUTE on these two functions and on the
-- clean-up's `api_delete_expired_idempotency_keys`; no INSERT, UPDATE, DELETE or TRUNCATE, on
-- the table or any column (a table-level REVOKE takes the column grants with it, and the check
-- below fails the migration if any are left). So a stolen application connection can no longer
-- rewrite or expire a key, nor overwrite a stored response. It can still claim keys no one
-- holds (for any tenant and user, since one role serves them all), read the stored responses
-- through SELECT, delete keys already expired more than the clean-up's grace period ago, and
-- answer a key it claimed itself and committed without a response; that last one forges a
-- replay only for a key a client sends later, which it would have to guess (erpcraft-client's
-- keys are 128 random bits).
--
-- Both functions are SECURITY DEFINER, owned by `erpcraft_owner`, with the search path pinned
-- to pg_catalog, this schema, then pg_temp, so no session's objects can stand in for the table
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why). EXECUTE is revoked from
-- PUBLIC and granted to the application role alone. Existing rows are untouched.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);

SET LOCAL ROLE erpcraft_owner;

-- Claims `idem_key` of `tenant`'s user `app_user` for the request whose SHA-256 is `hash`, for
-- `lifetime_secs` (at least an hour, at most seven days); true when the caller now holds it.
-- Holds the key's row lock until the caller's transaction ends.
CREATE FUNCTION api_claim_idempotency_key(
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
                   response_location = NULL
             WHERE k.expires_at <= now()
            RETURNING 1
        )
        SELECT EXISTS (SELECT 1 FROM claimed)
    $$;

-- Puts a response on `idem_key`'s row of `tenant`'s user `app_user` if the row has none yet;
-- true when it did.
CREATE FUNCTION api_save_idempotency_response(
    tenant bigint, app_user bigint, idem_key text, reply_status smallint, reply_body text,
    reply_location text)
    RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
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

DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_claim_idempotency_key(bigint, bigint, text, bytea, bigint) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_save_idempotency_response(bigint, bigint, text, smallint, text, text) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

REVOKE ALL ON FUNCTION api_claim_idempotency_key(bigint, bigint, text, bytea, bigint),
    api_save_idempotency_response(bigint, bigint, text, smallint, text, text)
    FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION api_claim_idempotency_key(bigint, bigint, text, bytea, bigint),
    api_save_idempotency_response(bigint, bigint, text, smallint, text, text)
    TO erpcraft_app;

-- The table-level REVOKE takes the column-level INSERT and UPDATE grants with it.
REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON api_idempotency_keys FROM erpcraft_app, PUBLIC;

DO $$
BEGIN
    IF has_table_privilege('erpcraft_app', 'api_idempotency_keys', 'INSERT, UPDATE, DELETE, TRUNCATE')
       OR has_any_column_privilege('erpcraft_app', 'api_idempotency_keys', 'INSERT, UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may still write api_idempotency_keys directly';
    END IF;
END
$$;

RESET ROLE;
