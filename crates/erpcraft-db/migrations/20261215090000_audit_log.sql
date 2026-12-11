-- SPDX-License-Identifier: AGPL-3.0-only
-- The audit log (#62): one row for every create, change, delete, submit and cancel of a record,
-- written by erpcraft-audit on the transaction that makes the change, so the row commits or rolls
-- back with it. Written new; not a record type.
--
-- - Why not a record type: the table is insert-only (a record type's table is updated and
--   deleted through the generic API), its time is set by the database and never by the
--   application, its actor may be the system (no user), its changes are `jsonb` (no field kind
--   holds JSON), and it has no name, `modified_at`, routes or permission rules of its own: a
--   record's history is read with the permission to read the record. `tests/schema_drift.rs`
--   compares only the tables generated from record types, so this table is outside it.
-- - Columns:
--   - `tenant_id` leads the key, as everywhere; `id` is an identity, so rows of one record read
--     back in the order they were written.
--   - `record_type`, `record_id`: the record, by its record type's name and its numeric id. No
--     foreign key: the record type is any table, and a deleted record keeps its history.
--   - `record_name`: the record's name when the row was written, or NULL when the name is the
--     value of a personal field (a user is named by their email; see erasure below).
--   - `operation`: `create`, `change`, `delete`, `submit` or `cancel`
--     (`erpcraft_core::audit::Operation`).
--   - `user_id`: the user who acted, or NULL for a system action, and then `system_actor` says
--     which one, as a lower snake case word (`migration`, `seeding`, a background job's name);
--     exactly one of the two is set. No foreign key to the user: the history must outlive a
--     deleted user, and an update or delete cascading here would be refused anyway.
--   - `recorded_at`: the database's `now()`, the start of the transaction, held in UTC like
--     every `timestamptz`. The application is not granted the column, so it cannot set it.
--   - `changes`: `erpcraft_core::audit::Changes` as JSON, an object
--     (`{"fields": [...], "rows": [...]}`).
-- - Indexes: a record's history (`tenant_id, record_type, record_id, id`) and what one user did
--   (`tenant_id, user_id, recorded_at`, system actions left out).
-- - Insert-only, like the ledger (`20261209120000_ledger_balance.sql`): a statement trigger
--   refuses UPDATE, DELETE and TRUNCATE with `23001` (restrict_violation) even when they would
--   touch no row, and the application role is granted SELECT and INSERT only (INSERT on every
--   column but `id` and `recorded_at`). The table and its trigger function belong to
--   `erpcraft_owner`, like everything else (`20261210100000_ledger_roles.sql`), so only the
--   owner could disable the trigger.
--
-- Personal data and lawful erasure (GDPR article 17; `docs/plan.md`, "GDPR, CCPA"):
--
-- - The table holds no personal values, so erasing a person never edits history. A field marked
--   `personal` in its record type's definition is written only as "changed"
--   (`{"kind": "personal", "field": "email"}`), never with its old or new value; a field marked
--   `sensitive` (a secret) is not written at all; a record named by a personal field gets no
--   `record_name`. The actor is a bare user id, never an email or a name.
-- - A lawful erasure is carried out on the person's own record (a user today; an employee or a
--   contact later), by deleting it or overwriting its personal fields through the ordinary path,
--   which writes its own audit row: a `delete` or a `change` naming the fields that changed and
--   none of their values. Every row already here stays as it is: it says truly that this user
--   changed that field of that record at that time, and once the record is erased the ids it
--   keeps lead to nobody.
-- - Why markers and not keyed digests of the values: a digest of a short value (an email, a
--   phone number) can be recovered by trying values with the key, and it is still personal data
--   (pseudonymised, GDPR recital 26), so erasure would mean a key per person to destroy. A
--   marker keeps who, when, which record and which field, and the current value lives in the
--   record while it lawfully exists.
-- - What this relies on: every field holding personal data is marked `personal` in its
--   definition, free text included; a record type whose module names its records itself (a
--   custom naming rule) must not put personal data into the name. A value written here by
--   mistake (a field not yet marked) can only be removed by the owner, outside the application,
--   in a reviewed migration; the application can never touch a row.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE audit_log (
    tenant_id    bigint       NOT NULL REFERENCES tenants (id),
    id           bigint       GENERATED ALWAYS AS IDENTITY,
    record_type  varchar(63)  NOT NULL,
    record_id    bigint       NOT NULL,
    record_name  varchar(140),
    operation    varchar(16)  NOT NULL,
    user_id      bigint,
    system_actor varchar(63),
    recorded_at  timestamptz  NOT NULL DEFAULT now(),
    changes      jsonb        NOT NULL,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT audit_log_record_type_shape CHECK (record_type ~ '^[a-z][a-z0-9_]*$'),
    CONSTRAINT audit_log_operation
        CHECK (operation IN ('create', 'change', 'delete', 'submit', 'cancel')),
    CONSTRAINT audit_log_one_actor CHECK ((user_id IS NULL) <> (system_actor IS NULL)),
    CONSTRAINT audit_log_system_actor_shape CHECK (system_actor ~ '^[a-z][a-z0-9_]*$'),
    CONSTRAINT audit_log_changes_object CHECK (jsonb_typeof(changes) = 'object')
);

-- A record's history, newest first by id.
CREATE INDEX audit_log_record ON audit_log (tenant_id, record_type, record_id, id);
-- What one user did, by time.
CREATE INDEX audit_log_user ON audit_log (tenant_id, user_id, recorded_at)
    WHERE user_id IS NOT NULL;

-- Raises restrict_violation (23001) for any UPDATE, DELETE or TRUNCATE of the audit log.
CREATE FUNCTION audit_log_refuse_change() RETURNS trigger
    LANGUAGE plpgsql
AS $$
BEGIN
    RAISE EXCEPTION USING
        ERRCODE = 'restrict_violation',
        TABLE = TG_TABLE_NAME,
        MESSAGE = format('%s is insert-only: %s refused', TG_TABLE_NAME, TG_OP),
        HINT = 'History is never edited: what happens next is a new row.';
END;
$$;

-- The function runs with a search path pinned to pg_catalog, this schema, then pg_temp last
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.audit_log_refuse_change() '
        'SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

-- Statement-level, so the change is refused even when it would match no rows.
CREATE TRIGGER audit_log_insert_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON audit_log
    FOR EACH STATEMENT
    EXECUTE FUNCTION audit_log_refuse_change();

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON audit_log FROM erpcraft_app, PUBLIC;

-- Read, and append every column but the id and the time, which the database sets.
GRANT SELECT ON audit_log TO erpcraft_app;
GRANT INSERT (tenant_id, record_type, record_id, record_name, operation, user_id, system_actor,
              changes)
    ON audit_log TO erpcraft_app;

RESET ROLE;
