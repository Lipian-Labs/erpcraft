-- SPDX-License-Identifier: AGPL-3.0-only
-- An operator as the actor of an audit row and of a security event (#94): the set-up program
-- (`erpcraft-admin`) creates tenants and users, disables and enables users and sets passwords
-- with no ERPCraft user signed in, as the person at the machine who ran it. Their rows are
-- written by erpcraft-audit (`record_by_operator`, `record_tenant_created`,
-- `record_password_set_by_operator`) on the transaction that makes the change, like every other
-- row. Written new.
--
-- - `audit_log.os_user`: the operating-system account that ran the program, as the program read
--   it from its environment, or NULL for every row an ERPCraft user or a part of ERPCraft with
--   nobody at the keyboard wrote. Such a row is a system row: `system_actor` names the program
--   (`erpcraft_admin`) and `user_id` stays NULL, so `audit_log_one_actor` holds unchanged and the
--   readers of the log (a record's history, the change feed) read it as any system row. The new
--   check lets `os_user` be set only next to a `system_actor`.
-- - Why a column and not the name inside `system_actor`: that column is a lower snake case word
--   from the code (`audit_log_system_actor_shape`), which says which part of ERPCraft acted; an
--   account name is typed by nobody in the code and has another shape (`DOMAIN\name`,
--   `name@realm`). One column each keeps both checks.
-- - A tenant's creation is a row too: `record_type` is `tenants`, the table's name (not a record
--   type: the table is written by hand in `20261211090000_tenants_and_companies.sql`, and
--   erpcraft-meta reserves the name, so no record type can take it later), `record_id` the
--   tenant's own id, `record_name` its name, `operation` `create`. A record's history is read by
--   the record type's permission rules, so no reader of the application reaches these rows yet;
--   the change feed carries them to no subscriber, because nobody can subscribe to a record type
--   the schema lacks.
-- - `security_events` takes the same actor: `actor_user_id` may now be NULL, and then
--   `system_actor` names the program and `os_user` the account, for a password the set-up
--   program set (`password_reset`: the first password of a user it creates, or `user
--   reset-password`). Exactly one of `actor_user_id` and `system_actor` is set.
--   `security_events_actor` is replaced by the same rule written so that a missing user cannot
--   slip through it (a comparison with NULL is NULL, which a CHECK lets pass): a change is made by
--   the user themself, a reset by anyone or anything else.
-- - Existing rows: `ADD COLUMN` of a nullable column with no default rewrites nothing, and every
--   existing row has `os_user` NULL and, in `security_events`, `actor_user_id` set and
--   `system_actor` NULL, which every new check accepts. The checks are validated in this step:
--   no database holds real books yet. `ALTER TABLE` is not an `UPDATE`, so the insert-only
--   triggers do not fire, and they stay as they are: both tables refuse UPDATE, DELETE and
--   TRUNCATE for everyone, these rows included.
-- - Grants: the application role gets nothing new. Its INSERT stays on the columns the earlier
--   migrations name, so it can write neither `os_user` nor a security event's `system_actor`:
--   only the owner, which the set-up program acts as, writes an operator's row. Its table-wide
--   SELECT covers the new columns. The check at the end fails the migration otherwise. It may
--   still name a `system_actor` in `audit_log`, as before, so a row under the set-up program's
--   name must carry its account (`audit_log_set_up_program_names_its_account`): the application
--   role cannot write one, and a record's history never shows a forged set-up row.
--
-- Personal data: an account name on the server's machine can name a person, so `os_user` is the
-- one value in these tables that can be personal. It is kept on purpose: a row made with no
-- ERPCraft user must still say who is answerable for it, and that person is an administrator of
-- the installation, not someone whose data a tenant keeps. It is never a tenant's user's email
-- or name, it is written only by the set-up program, and removing one (as any value written
-- here) is the owner's act outside the application, in a reviewed migration.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE audit_log
    ADD COLUMN os_user varchar(255),
    ADD CONSTRAINT audit_log_os_user_of_system_actor
        CHECK (os_user IS NULL OR system_actor IS NOT NULL),
    -- A row that says the set-up program made it names the account that ran it. The application
    -- role cannot write `os_user`, so it cannot write a row under the set-up program's name.
    ADD CONSTRAINT audit_log_set_up_program_names_its_account
        CHECK (system_actor IS DISTINCT FROM 'erpcraft_admin' OR os_user IS NOT NULL),
    -- Not empty, and no ASCII control character (a line break would forge a second line in a
    -- listing of the log).
    ADD CONSTRAINT audit_log_os_user_shape
        CHECK (os_user <> '' AND os_user !~ '[\x01-\x1F\x7F]');

ALTER TABLE security_events
    ALTER COLUMN actor_user_id DROP NOT NULL,
    ADD COLUMN system_actor varchar(63),
    ADD COLUMN os_user varchar(255);

ALTER TABLE security_events DROP CONSTRAINT security_events_actor;

ALTER TABLE security_events
    ADD CONSTRAINT security_events_one_actor
        CHECK ((actor_user_id IS NULL) <> (system_actor IS NULL)),
    ADD CONSTRAINT security_events_actor
        CHECK ((event = 'password_changed') = (actor_user_id IS NOT DISTINCT FROM user_id)),
    ADD CONSTRAINT security_events_system_actor_shape
        CHECK (system_actor ~ '^[a-z][a-z0-9_]*$'),
    ADD CONSTRAINT security_events_os_user_of_system_actor
        CHECK (os_user IS NULL OR system_actor IS NOT NULL),
    ADD CONSTRAINT security_events_os_user_shape
        CHECK (os_user <> '' AND os_user !~ '[\x01-\x1F\x7F]');

-- The application may read an operator's rows and may not write one.
DO $$
BEGIN
    IF has_column_privilege('erpcraft_app', 'audit_log', 'os_user', 'INSERT')
       OR has_column_privilege('erpcraft_app', 'security_events', 'os_user', 'INSERT')
       OR has_column_privilege('erpcraft_app', 'security_events', 'system_actor', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app may write an operator''s row; only the owner may';
    END IF;
    IF NOT has_column_privilege('erpcraft_app', 'audit_log', 'os_user', 'SELECT')
       OR NOT has_column_privilege('erpcraft_app', 'security_events', 'os_user', 'SELECT')
       OR NOT has_column_privilege('erpcraft_app', 'security_events', 'system_actor', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app can''t read an operator''s rows';
    END IF;
END
$$;

RESET ROLE;
