-- SPDX-License-Identifier: AGPL-3.0-only
-- erpcraft-server's clean-up job (#45) deletes expired idempotency keys and old rate-limit
-- windows as the application role. `20261216090000_api_idempotency_and_rate_limits.sql` left the
-- clean-up to "a job acting as the owner" and granted no DELETE; this migration still grants
-- none. It adds two functions that delete only what has expired, owned by `erpcraft_owner`, and
-- lets the application role execute them and nothing more. Written new.
--
-- - `api_delete_expired_idempotency_keys(batch_size)` deletes keys that expired more than the
--   grace period ago (`expires_at <= now() - interval '10 minutes'`), in the pick and again on
--   the row it locks, so a key that a new request takes over between the two is kept.
--
--   The grace period, 10 minutes: a write's transaction fixes `now()` when it begins, but its
--   snapshot is taken by its first statement, the claim. A retry that began just before its
--   key expired would, without the grace, find the row deleted by a sweep that ran in between,
--   claim the key as new and do the write a second time instead of replaying it. The gap from a
--   transaction's start to its claim is a few round trips, and each is bounded by the server's
--   timeouts (`statement_timeout` 20 s, `idle_in_transaction_session_timeout` 60 s, both
--   erpcraft-server's `PoolSettings` defaults), so 10 minutes leaves a wide margin. The server's
--   own takeover of an expired key (`expires_at <= now()`) is unchanged: a key that expired is
--   claimed again as new whether or not the clean-up has deleted it yet.
-- - `api_delete_old_rate_limit_windows(batch_size, retention_secs)` deletes windows whose
--   `window_start` is more than `retention_secs` old, and never less than 660 seconds: the
--   length of a window, 60 seconds (erpcraft-server's `rate_limit::counter::WINDOW_SECS`), plus
--   a grace period of 10 minutes. A request's counting statement picks its window from the time
--   it starts and may reach the row up to a `statement_timeout` (20 s) later; were the window
--   deleted in between, it would recreate it with a count of one. So no window a request may
--   still be counting in is deleted, whatever the caller passes. The server raises its own
--   setting to the same floor (`MIN_RATE_LIMIT_RETENTION`), and a unit test there checks this
--   file names it. At most 100 years (3,155,760,000 seconds) are used, so the interval stays
--   in Postgres' range.
--
-- Each takes a batch size and returns how many rows it deleted. At least 1 and at most 10,000
-- rows are deleted per call, whatever is asked: ten times erpcraft-server's default batch of
-- 1,000, so a call as the application role can't take the whole backlog in one statement and
-- hold its row locks for long. The server lowers a larger configured batch to the same
-- `MAX_CLEANUP_BATCH_SIZE`, and a unit test there checks this file names it. A call is
-- one statement: it picks at most a batch of rows by the clean-up index (`ORDER BY ... LIMIT`)
-- and deletes them by primary key, so no call holds many row locks for long; the server calls
-- again while batches come back full.
--
-- Why functions and not `GRANT DELETE`: with DELETE the application role could remove any key
-- or any window, so a bug or an attacker holding its connection could reset every client's rate
-- limit. The functions can only remove what the clean-up would, and a window's `window_start`
-- can't be changed, so windows are fully protected. Keys are not: the application role may move
-- a key's `expires_at` (it needs to, to take over an expired key), the server treats a key
-- moved into the past as expired at once, and the function deletes a key whose `expires_at` was
-- moved more than the grace period into the past, with no wait: it compares the stored time,
-- not when it was written. So a stolen connection can still make the server forget a key whose
-- write may be retried, and delete it; the functions only keep it from deleting live keys
-- without first rewriting each one.
--
-- Both are SECURITY DEFINER, so they delete as their owner, with the search path pinned to this
-- schema then pg_temp last, so no session's objects can stand in for these tables
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why). EXECUTE is revoked from
-- PUBLIC and granted to the application role alone. Existing rows are untouched.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);

SET LOCAL ROLE erpcraft_owner;

-- Deletes up to `batch_size` keys expired for more than the grace period (see the header),
-- oldest expiry first; returns how many.
CREATE FUNCTION api_delete_expired_idempotency_keys(batch_size integer)
    RETURNS bigint
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        WITH gone AS (
            DELETE FROM api_idempotency_keys AS k
             USING (SELECT tenant_id, user_id, idempotency_key
                      FROM api_idempotency_keys
                     WHERE expires_at <= now() - interval '10 minutes'
                     ORDER BY expires_at
                     LIMIT least(greatest(batch_size, 1), 10000)) AS old
             WHERE k.tenant_id = old.tenant_id
               AND k.user_id = old.user_id
               AND k.idempotency_key = old.idempotency_key
               AND k.expires_at <= now() - interval '10 minutes'
            RETURNING 1
        )
        SELECT count(*) FROM gone
    $$;

-- Deletes up to `batch_size` rate-limit windows that started more than `retention_secs` ago
-- (at least 660, at most 100 years), oldest first; returns how many.
CREATE FUNCTION api_delete_old_rate_limit_windows(batch_size integer, retention_secs bigint)
    RETURNS bigint
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        WITH gone AS (
            DELETE FROM api_rate_limits AS r
             USING (SELECT bucket, window_start
                      FROM api_rate_limits
                     WHERE window_start < now()
                           - least(greatest(retention_secs, 660), 3155760000) * interval '1 second'
                     ORDER BY window_start
                     LIMIT least(greatest(batch_size, 1), 10000)) AS old
             WHERE r.bucket = old.bucket
               AND r.window_start = old.window_start
            RETURNING 1
        )
        SELECT count(*) FROM gone
    $$;

DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_delete_expired_idempotency_keys(integer) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
    EXECUTE format(
        'ALTER FUNCTION %1$I.api_delete_old_rate_limit_windows(integer, bigint) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

REVOKE ALL ON FUNCTION api_delete_expired_idempotency_keys(integer),
    api_delete_old_rate_limit_windows(integer, bigint) FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION api_delete_expired_idempotency_keys(integer),
    api_delete_old_rate_limit_windows(integer, bigint) TO erpcraft_app;

RESET ROLE;
