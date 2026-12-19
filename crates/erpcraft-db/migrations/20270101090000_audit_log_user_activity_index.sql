-- SPDX-License-Identifier: AGPL-3.0-only
-- What one user did, in id order (#26): an index on `audit_log (tenant_id, user_id, id)` for
-- erpcraft-audit's `user_activity`, which reads a user's rows newest first by id
-- (`WHERE tenant_id = $1 AND user_id = $2 AND id < $3 ORDER BY id DESC LIMIT $4`). Written new.
--
-- - Why a new index: `audit_log_user` (`20261215090000_audit_log.sql`) is on
--   `(tenant_id, user_id, recorded_at)`, so a page by id would have to read and sort every row
--   of the user. With `id` as the last column, a page is one backward range scan that stops at
--   the limit, the way `audit_log_record` serves a record's history.
-- - Partial as `audit_log_user` is: rows written by a system actor have no user and are never
--   asked for by user. `user_id = $2` implies `user_id IS NOT NULL`, so the planner may use it.
-- - The old index stays: nothing in ERPCraft reads a user's rows by time today, and dropping it
--   is a change of its own.
-- - Why not `CREATE INDEX CONCURRENTLY`: the migration runner owns nothing itself and reaches
--   the table's owner only through `SET LOCAL ROLE erpcraft_owner` inside the migration's
--   transaction (see `erpcraft-admin`'s `privileges.rs`). A `-- no-transaction` migration has no
--   transaction to set it in, and sqlx sends a migration as one query string, which Postgres runs
--   as one implicit transaction when it holds more than one statement, where `CONCURRENTLY` is
--   refused. So the build takes the plain lock: inserts into `audit_log` wait while it runs
--   (reads go on). No database holds real books yet, so the table is small and the wait short.
--   A database with a large audit log should run this migration at a quiet time.
-- - Row-level security and grants are unchanged: an index needs neither.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

-- What one user did, newest first by id.
CREATE INDEX audit_log_user_activity ON audit_log (tenant_id, user_id, id)
    WHERE user_id IS NOT NULL;

RESET ROLE;
