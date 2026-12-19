-- SPDX-License-Identifier: AGPL-3.0-only
-- The attachment sweep takes the least recently tried entries first (#45, from the review of
-- #64). Written new.
--
-- Until now `attachment_sweep_next` listed the oldest queued entries first. An entry whose sweep
-- keeps failing (the content store refuses to remove that object) stays queued, so enough of them
-- at the head of the queue filled every batch, and a healthy entry queued after them was never
-- reached. Now every entry records when a sweep last tried it, and the next batch is the entries
-- never tried, oldest first, then the least recently tried: a failing entry goes behind the rest
-- once tried, and an entry queued after any number of failing ones is reached within a bounded
-- number of passes (failing entries ahead of it divided by the batch size, plus one).
--
-- - `attachment_sweep_queue.tried_at`: when a sweep last began on the entry, by the database's
--   clock; NULL for an entry no sweep has tried yet, which is every entry queued before this
--   migration and every entry the trigger queues (it names only the tenant and the digest).
--   Nullable with no default, so adding it rewrites no row and takes the table's lock only for a
--   moment. A default (`now()`, or `-infinity` to save the `NULLS FIRST`) would claim a try that
--   never happened, or make "never tried" a magic value. An entry a sweep clears and the trigger
--   queues again is a fresh row, never tried: a new delete is news.
-- - The order: `tried_at NULLS FIRST, queued_at`. Never tried before tried; among the never
--   tried, oldest first, as before; among the tried, least recently tried first; equal times
--   by `queued_at`, the existing order.
-- - `attachment_sweep_queue_next`, an index on that order, so a batch is read from the start of
--   an index and stops at the limit, as `attachment_sweep_queue_age` served the old order. That
--   index stays: dropping it is a change of its own, though nothing reads by it any more. A plain
--   `CREATE INDEX` in the migration's transaction, not `CONCURRENTLY`
--   (`20270101090000_audit_log_user_activity_index.sql` says why): deletes of attachments, whose
--   trigger inserts into the queue, wait while it builds. The queue holds only contents waiting
--   for a sweep, so it is small and the wait short.
-- - `attachment_sweep_next(max_rows)`: replaced with the same signature, result and guard, and
--   the new order. `CREATE OR REPLACE` keeps its owner and grants but resets its other
--   properties, so its search path is pinned again below.
-- - `attachment_sweep_mark_tried(tenant, digest)`: the one way to write `tried_at`. It sets the
--   entry's `tried_at` to `now()` (the call's own transaction on the pool, so the moment of the
--   call) and answers `tried`; `busy` if another transaction holds the entry's row (another sweep
--   has taken it: it skips the row with `SKIP LOCKED` rather than wait for that sweep's removal
--   from the store, so two sweeps never wait on each other here, as the content's advisory lock,
--   tried without waiting, keeps them apart in the sweep itself); `gone` if there is no such
--   entry. A cross-tenant function like `attachment_sweep_next`: the sweep calls it on the pool,
--   with no tenant set, before it sweeps the entry in a transaction of its own, so the try is
--   recorded whether that transaction removes the content, keeps it, finds it busy, fails or
--   never ends. SECURITY DEFINER, owned by `erpcraft_owner`, guarded by `require_no_tenant()`,
--   search path pinned, executable by the application role alone.
-- - Who may write the column: only that function. The application role keeps `SELECT` and
--   `DELETE` on the queue and gets no `UPDATE`, so it can never set a try in the future (which
--   would hold an entry back) or clear one; the closing check refuses an `UPDATE` grant. The
--   most the function lets the application do is mark an entry tried now, which only moves it
--   behind the others: less than the `DELETE` it already has.
-- - Row-level security is unchanged: the queue keeps its one `tenant_isolation` policy, and the
--   two functions, as the owner, read every tenant's entries as `attachment_sweep_next` did.
-- - While an older server still runs: its sweep reads through the replaced function, so it takes
--   the new order; it never marks a try, so the entries it alone fails stay never tried and keep
--   the old order among themselves, as before this change. Its insert (the trigger's) and delete
--   name only the old columns. Nothing it does is refused.
--
-- Existing rows: none is rewritten; each keeps NULL (never tried).

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE attachment_sweep_queue ADD COLUMN tried_at timestamptz;

-- The sweep's order: never tried first, then least recently tried; ties by age.
CREATE INDEX attachment_sweep_queue_next
    ON attachment_sweep_queue (tried_at NULLS FIRST, queued_at);

-- The `max_rows` entries of the attachment sweep's queue a sweep takes next, of every tenant:
-- never tried first, oldest first, then the least recently tried.
CREATE OR REPLACE FUNCTION attachment_sweep_next(max_rows bigint)
    RETURNS TABLE (tenant_id bigint, sha256 text)
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        SELECT q.tenant_id, q.sha256::text
          FROM attachment_sweep_queue AS q
         ORDER BY q.tried_at NULLS FIRST, q.queued_at
         LIMIT max_rows
    $$;

-- Records that a sweep begins on `tenant`'s entry for `digest`, now: `tried`; `busy` if another
-- transaction holds the entry's row (skipped, not waited for); `gone` if there is none.
CREATE FUNCTION attachment_sweep_mark_tried(tenant bigint, digest text)
    RETURNS text
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT require_no_tenant();
        WITH target AS (
            SELECT l.tenant_id, l.sha256
              FROM attachment_sweep_queue AS l
             WHERE l.tenant_id = tenant AND l.sha256 = digest
               FOR UPDATE SKIP LOCKED
        ), stamped AS (
            UPDATE attachment_sweep_queue AS q
               SET tried_at = now()
              FROM target AS t
             WHERE q.tenant_id = t.tenant_id AND q.sha256 = t.sha256
            RETURNING 1
        )
        SELECT CASE
                 WHEN EXISTS (SELECT FROM stamped) THEN 'tried'
                 WHEN EXISTS (SELECT FROM attachment_sweep_queue AS e
                               WHERE e.tenant_id = tenant AND e.sha256 = digest) THEN 'busy'
                 ELSE 'gone'
               END
    $$;

-- Both run with their search path pinned to pg_catalog, this schema, then pg_temp last, so no
-- session's objects can stand in for these tables
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.attachment_sweep_next(bigint) '
        'SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
    EXECUTE format(
        'ALTER FUNCTION %1$I.attachment_sweep_mark_tried(bigint, text) '
        'SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

REVOKE ALL ON FUNCTION attachment_sweep_mark_tried(bigint, text) FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION attachment_sweep_mark_tried(bigint, text) TO erpcraft_app;

-- Both functions are guarded and pinned, the application may execute them and nobody else may,
-- and the application role can't write `tried_at` itself.
DO $$
DECLARE
    here oid := (SELECT n.oid FROM pg_namespace AS n WHERE n.nspname = current_schema());
    unguarded text;
BEGIN
    SELECT string_agg(f.oid::regprocedure::text, ', ' ORDER BY f.oid::regprocedure::text)
      INTO unguarded
      FROM pg_proc AS f
     WHERE f.pronamespace = here
       AND f.proname IN ('attachment_sweep_next', 'attachment_sweep_mark_tried')
       AND (NOT f.prosecdef
            OR f.prosrc !~ 'require_no_tenant\('
            OR NOT has_function_privilege('erpcraft_app', f.oid, 'EXECUTE')
            OR has_function_privilege('public', f.oid, 'EXECUTE')
            OR NOT EXISTS (SELECT FROM unnest(f.proconfig) AS setting
                            WHERE setting LIKE 'search\_path=pg\_catalog, %, pg\_temp'));
    IF unguarded IS NOT NULL THEN
        RAISE EXCEPTION 'sweep functions without their guard, pinned path or grants: %',
            unguarded;
    END IF;
    IF (SELECT count(*) FROM pg_proc AS f
         WHERE f.pronamespace = here
           AND f.proname IN ('attachment_sweep_next', 'attachment_sweep_mark_tried')) <> 2 THEN
        RAISE EXCEPTION 'expected one attachment_sweep_next and one attachment_sweep_mark_tried';
    END IF;
    IF has_column_privilege('erpcraft_app', 'attachment_sweep_queue', 'tried_at', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'attachment_sweep_queue', 'UPDATE') THEN
        RAISE EXCEPTION 'the application role may write attachment_sweep_queue.tried_at';
    END IF;
END
$$;

RESET ROLE;
