-- SPDX-License-Identifier: AGPL-3.0-only
-- Which set-up a confirm finishes (#119): each two-factor set-up begun gets an id, so a screen
-- that shows one set-up's secret cannot confirm another set-up begun meanwhile in another session
-- of the same person. Written new; not a record type.
--
-- - `two_factor_secrets.setup_id`: a random UUID the server makes (`gen_random_uuid()`, in the
--   statement that inserts the set-up) and hands to the client with the secret. A confirm that
--   names an id other than the pending set-up's is refused (`CONFLICT`) before its code is looked
--   at; a confirm that names none (an older client) confirms the pending set-up, as before. The id
--   is not a secret and proves nothing by itself: the code is still checked. It stays on the row
--   once the set-up is confirmed, and goes with it.
-- - Row-level security: `two_factor_secrets` keeps its `tenant_isolation` policy
--   (`20261228090000_two_factor.sql`); a new column changes nothing of it.
-- - Grants: the application role inserts the id with the set-up (a column grant, like the other
--   columns it inserts) and reads it (a table grant). It never updates it: the column has no
--   update grant, like the salt and the key id.
--
-- Existing rows: `ADD COLUMN` with no default rewrites no row. A row begun before this migration
-- has no id (NULL): a confirm that names none confirms it, and one that names any id is refused,
-- since no client was ever given that row's id.
--
-- Personal data: none. The id is random and says nothing about the person.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE two_factor_secrets
    ADD COLUMN setup_id uuid;

GRANT INSERT (setup_id) ON two_factor_secrets TO erpcraft_app;

-- The closing checks: the application role inserts and reads the id and cannot change it, and the
-- table still has its one policy.
DO $$
DECLARE
    here oid := (SELECT n.oid FROM pg_namespace AS n WHERE n.nspname = current_schema());
BEGIN
    IF has_column_privilege('erpcraft_app', 'two_factor_secrets', 'setup_id', 'UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may rewrite a set-up''s id; nobody may';
    END IF;
    IF NOT has_column_privilege('erpcraft_app', 'two_factor_secrets', 'setup_id', 'INSERT')
       OR NOT has_column_privilege('erpcraft_app', 'two_factor_secrets', 'setup_id', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app can''t insert or read a set-up''s id';
    END IF;
    IF NOT EXISTS (SELECT FROM pg_class AS c
                    WHERE c.relnamespace = here AND c.relname = 'two_factor_secrets'
                      AND c.relrowsecurity AND NOT c.relforcerowsecurity
                      AND (SELECT count(*) FROM pg_policy AS p WHERE p.polrelid = c.oid) = 1
                      AND EXISTS (SELECT FROM pg_policy AS p
                                   WHERE p.polrelid = c.oid AND p.polname = 'tenant_isolation'))
    THEN
        RAISE EXCEPTION 'two_factor_secrets is not under the tenant_isolation policy alone';
    END IF;
END
$$;

RESET ROLE;
