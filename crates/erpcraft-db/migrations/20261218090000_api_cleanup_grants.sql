-- SPDX-License-Identifier: AGPL-3.0-only
-- erpcraft-server's clean-up job (#45) deletes expired idempotency keys and old rate-limit
-- windows as the application role, so the application role may now delete from the two tables
-- of `20261216090000_api_idempotency_and_rate_limits.sql`, which left the clean-up to "a job
-- acting as the owner" and granted no DELETE. Written new.
--
-- The job runs in every server, on an interval, and deletes in bounded batches: each statement
-- picks at most a batch of rows by the clean-up index (`ORDER BY ... LIMIT`) and deletes them by
-- primary key, so no statement holds many row locks for long.
--
-- - `api_idempotency_keys`: rows with `expires_at <= now()`. A key that a new request takes
--   over between the pick and the delete is kept: the delete checks `expires_at` again on the
--   row it locks.
-- - `api_rate_limits`: rows whose `window_start` is more than an hour old (the server's
--   `CleanupConfig::rate_limit_retention`).
--
-- Nothing else changes: DELETE on these two tables only, which hold the API's own short-lived
-- state, never books or a record a user wrote. Existing rows are untouched.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);

SET LOCAL ROLE erpcraft_owner;

GRANT DELETE ON api_idempotency_keys, api_rate_limits TO erpcraft_app;

RESET ROLE;
