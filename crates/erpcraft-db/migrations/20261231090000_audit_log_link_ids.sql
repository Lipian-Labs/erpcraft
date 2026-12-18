-- SPDX-License-Identifier: AGPL-3.0-only
-- What a deleted record linked to, by id, kept on its delete's audit row (#49), so the change
-- feed can send the delete to every user who could read the record, not only to those who read
-- every record of its type. Written new.
--
-- - `audit_log.link_ids`: for a `delete` row, a JSON object of the deleted record's link fields
--   and the id each held, `null` for an empty link (`{"country": 3, "parent_company": null}`),
--   `{}` for a record type with no link field; NULL for every other operation. erpcraft-audit
--   writes it (`deleted_links.rs`) from the record as erpcraft-records read it before the
--   delete. With the record's id (`record_id`) these are the facts the permission check decides
--   on (`erpcraft_core::permissions::RecordFacts`; records have no owner yet), so erpcraft-server
--   decides read on a deleted record exactly as it would have on the stored one, with the user's
--   permissions as they are when the event is sent.
-- - Why ids and not the names `changes` already holds: a link's name can pass to another record
--   after the delete (a company renamed, another given the old name), so names looked up later
--   could name the wrong record. Ids never change and are taken at the delete.
-- - Personal data: no personal or sensitive link field is written (the audit log keeps neither
--   kind's value), so an id here never stands for a value the log would otherwise withhold. The
--   other ids lead to records, as `record_id` and `user_id` already do.
-- - Existing rows: `ADD COLUMN` of a nullable column with no default rewrites nothing, and every
--   existing row has `link_ids` NULL, which both checks accept. The change feed reads NULL as
--   "not kept" and sends such a delete, as before, only to users who may read every record of
--   its type. The checks are validated in this step: no database holds real books yet.
--   `ALTER TABLE` is not an `UPDATE`, so the insert-only trigger does not fire, and it stays: the
--   column is set at insert and never changed.
-- - Grants: the application role may now insert the column, as it inserts `changes`; its
--   table-wide `SELECT` already covers it. Row-level security already keeps every row of this
--   table to its tenant (`20261227090000_tenant_isolation.sql`); a new column needs no policy of
--   its own. The check at the end fails the migration if either grant is missing.
-- - Servers: a server built before this migration does not name the column and writes NULL, so
--   its deletes reach restricted users only as before. A server built after it names the column
--   in every insert and needs the migration first; its readiness (`/readyz`) stays 503 until the
--   migration has run.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE audit_log
    ADD COLUMN link_ids jsonb,
    -- Only a delete keeps them.
    ADD CONSTRAINT audit_log_link_ids_of_delete
        CHECK (link_ids IS NULL OR operation = 'delete'),
    -- An object whose every value is a number or null.
    ADD CONSTRAINT audit_log_link_ids_shape
        CHECK (link_ids IS NULL
               OR (jsonb_typeof(link_ids) = 'object'
                   AND NOT jsonb_path_exists(
                       link_ids, '$.* ? (@.type() != "number" && @.type() != "null")')));

GRANT INSERT (link_ids) ON audit_log TO erpcraft_app;

-- The application may write and read a delete's link ids.
DO $$
BEGIN
    IF NOT has_column_privilege('erpcraft_app', 'audit_log', 'link_ids', 'INSERT')
       OR NOT has_column_privilege('erpcraft_app', 'audit_log', 'link_ids', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app can''t write or read audit_log.link_ids';
    END IF;
END
$$;

RESET ROLE;
