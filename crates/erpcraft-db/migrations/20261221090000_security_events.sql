-- SPDX-License-Identifier: AGPL-3.0-only
-- Security events: an append-only record of what changes an account's security without
-- changing a field of its record, so the audit log (`20261215090000_audit_log.sql`) has no row
-- for it. Today one kind of event: a password set, as the user's own change (proving the current
-- password) or as an administrator's reset. Written by erpcraft-audit's `record_security_event`
-- on the transaction that sets the password, so the row commits or rolls back with it. Written
-- new; not a record type.
--
-- - Why not a new operation in the audit log: its `operation` check would have to be replaced
--   by a wider one, and every reader of the log (a record's history, the change feed, and
--   `erpcraft_core::audit::Operation`, which reads the column back) would have to learn an
--   operation that changes no field; the change feed would also tell everyone who may read a
--   user that their password changed. A table of its own keeps the audit log's rules as they
--   are and gives this one the same protections.
-- - Columns:
--   - `tenant_id` leads the key, as everywhere; `id` is an identity, so a user's events read back
--     in the order they were written. Both users are of the row's tenant: one tenant column
--     scopes the whole row.
--   - `event`: `password_changed` (users changing their own password) or `password_reset` (an
--     administrator setting someone else's).
--   - `user_id`: whose password was set. `actor_user_id`: who set it. A change is made by the
--     user themself and a reset by someone else (`security_events_actor`). No foreign keys, as in
--     the audit log: the record must outlive a deleted user.
--   - `recorded_at`: the database's `now()`, the start of the transaction, in UTC. The
--     application is not granted the column, so it cannot set it.
-- - Never held: the password, its hash, its length, or anything else derived from it.
-- - Index: one user's events by time.
-- - Insert-only, as the audit log: the same statement trigger function
--   (`audit_log_refuse_change`, which names the table it refuses) refuses UPDATE, DELETE and
--   TRUNCATE with `23001` even when they would touch no row, and the application role is granted
--   SELECT and INSERT only (INSERT on every column but `id` and `recorded_at`). The table belongs
--   to `erpcraft_owner`, like everything else (`20261210100000_ledger_roles.sql`), so only the
--   owner could disable the trigger.
-- - Personal data: ids only, as in the audit log; erasing a user leaves the ids leading to
--   nobody and edits no row.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE security_events (
    tenant_id     bigint       NOT NULL REFERENCES tenants (id),
    id            bigint       GENERATED ALWAYS AS IDENTITY,
    event         varchar(32)  NOT NULL,
    user_id       bigint       NOT NULL,
    actor_user_id bigint       NOT NULL,
    recorded_at   timestamptz  NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT security_events_event CHECK (event IN ('password_changed', 'password_reset')),
    CONSTRAINT security_events_actor
        CHECK ((event = 'password_changed') = (actor_user_id = user_id))
);

-- One user's events, by time.
CREATE INDEX security_events_user ON security_events (tenant_id, user_id, recorded_at);

-- Statement-level, so the change is refused even when it would match no rows.
CREATE TRIGGER security_events_insert_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON security_events
    FOR EACH STATEMENT
    EXECUTE FUNCTION audit_log_refuse_change();

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON security_events FROM erpcraft_app, PUBLIC;

-- Read, and append every column but the id and the time, which the database sets.
GRANT SELECT ON security_events TO erpcraft_app;
GRANT INSERT (tenant_id, event, user_id, actor_user_id) ON security_events TO erpcraft_app;

RESET ROLE;
