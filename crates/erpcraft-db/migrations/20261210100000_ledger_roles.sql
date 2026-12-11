-- SPDX-License-Identifier: AGPL-3.0-only
-- The two database roles the ledger's insert-only rule relies on (issue #44), the grants that give
-- the application nothing beyond SELECT and INSERT on the ledger tables, and the hardening that
-- keeps the application from shadowing the ledger tables with temporary ones.
--
-- Runs after 20261210090000_ledger_balance_once_per_journal.sql (its timestamp sorts first and it
-- merged first, so no database has this file without it): its pending table and trigger function
-- always exist here and are handled like the other ledger objects, without existence checks.
--
--   erpcraft_owner  owns every ledger object: the tables and their trigger functions. Only an owner
--                  (or a superuser) can disable, drop or replace the guards, so no running ERPCraft
--                  process is ever this role. NOLOGIN: migrations act as it, nobody logs in as it.
--   erpcraft_app    the role ERPCraft's server runs as: SELECT and INSERT on ledger_journals and
--                  ledger_postings, nothing else. NOLOGIN as well: the server's login role is
--                  made a member of it (GRANT erpcraft_app TO <login role>), so passwords and login
--                  names stay a deployment choice.
--
-- Roles are cluster-wide, so every database of a cluster shares these two. Give each environment
-- (development, test, staging, production) its own cluster: two environments on one cluster would
-- share one owner and one application role, and the application of one could read and append to
-- the other's books. The names are fixed rather than read from a setting (say a role prefix): a
-- setting has to be supplied identically to every later migration and every deployment script,
-- and a run that forgot it would quietly create and use a second pair of roles. Fixed names fail
-- loudly instead, through the checks below.
--
-- A role is created only if missing; an existing one is adopted only if it still looks like what
-- this migration creates, and the migration fails otherwise (fail closed). Both roles must be
-- NOLOGIN, NOSUPERUSER, NOCREATEROLE, NOCREATEDB, NOREPLICATION and NOBYPASSRLS; the owner's
-- only member may be the migration runner. The application role is checked on its effective
-- privileges, after the grants, by ledger_check_app_role below: inherited memberships (such as
-- pg_write_all_data) and parameter grants (such as SET on session_replication_role, which
-- Postgres 15 and later can give a non-superuser) count, not only direct grants. Two migrations
-- racing to create the same role (the tests run in parallel, one database each) are both fine:
-- the loser's duplicate error is caught and it checks the winner's role like any existing one.
--
-- Design choice: erpcraft_app is a NOLOGIN group role, never a login role itself. The server's
-- login role is made a member of it, and that login role must itself be plain (NOSUPERUSER,
-- NOCREATEROLE, owning nothing in the ledger). A login role with CREATEROLE that is a member of
-- erpcraft_app breaks the guarantee: before Postgres 16, CREATEROLE could grant itself membership
-- in any non-superuser role, erpcraft_owner included; from 16 it is still enough to create new
-- roles and hand them out. This migration cannot see or police the login roles granted
-- erpcraft_app later; the deployment must keep them plain.
--
-- No sequence grant is needed: the ids are identity columns, and Postgres draws an identity value
-- without checking privileges on its sequence. Granting USAGE would only let the application burn
-- ids by calling nextval itself.
--
-- The migration runner needs:
--   - CREATEROLE, only if either role is missing (a superuser always qualifies);
--   - to own the database and the ledger schema (or be a superuser), for the REVOKEs on them and
--     for granting erpcraft_owner USAGE and CREATE on the schema (Postgres requires CREATE of a
--     new owner);
--   - membership in erpcraft_owner WITH SET TRUE, granted beforehand by a superuser, to hand the
--     ledger objects over (ALTER ... OWNER TO needs it). INHERIT is not needed: the statements only
--     the owner may run (the table grants and the function settings) run under
--     SET ROLE erpcraft_owner, and the database and schema statements as the runner again.
-- This migration never grants membership itself, and fails with the steps to take if it is
-- missing. Granting erpcraft_owner CREATE on the schema is safe: it is NOLOGIN, and the checks
-- below refuse an application role that could act as it. The application never runs migrations.
--
-- `ledger_check_app_role(role, schema)` holds every check on the application role, so it can be
-- re-run on a live database as an audit and tested on throwaway roles (the tests cannot give the
-- shared erpcraft_app bad privileges without breaking every other test on the cluster). It raises
-- invalid_role_specification (0P000) when the role, through any attribute, membership or grant,
-- could change ledger rows, disable the guards or skip the balance check. It refuses, in order:
--   - a privileged attribute (LOGIN, SUPERUSER, CREATEROLE, CREATEDB, REPLICATION, BYPASSRLS);
--   - being able to act as erpcraft_owner, or ADMIN OPTION on any role;
--   - membership of pg_write_all_data, or of any role at all: erpcraft_app is a group role that
--     login roles join and that joins nothing, so it can never SET ROLE to an owner whose rights
--     come from ownership rather than from any ACL;
--   - owning, or reaching through membership, the owner of the database, of the ledger schema or
--     of any ledger_* table, sequence, index or function in it (this also covers implicit
--     memberships such as pg_database_owner, which pg_auth_members does not list);
--   - SET or ALTER SYSTEM on session_replication_role (it switches the ledger triggers off);
--   - more than SELECT and INSERT on ledger_journals or ledger_postings, or UPDATE or REFERENCES
--     on any of their columns; any privilege on ledger_balance_pending, table or column (UPDATE of
--     one column needs no SELECT and could move its own marks away); TEMPORARY on the database;
--     CREATE on the ledger schema; MAINTAIN on any of the three tables (Postgres 17 and later:
--     VACUUM FULL, CLUSTER, REINDEX and LOCK TABLE take locks that would block the ledger).
--   Role names are matched by their exact spelling (by oid from pg_roles), never cast through
--   text to regrole, which would fold a mixed-case name such as "MigrationRunner".
-- It reads only the catalogs, so it stays executable by anyone.

-- The ledger schema, captured once, before any SET ROLE: under SET ROLE erpcraft_owner "$user" in
-- the search_path names another schema, so current_schema() could change between the statements
-- below. Transaction-local: it ends with this migration. Every statement after this one names the
-- schema explicitly.
SELECT set_config('erpcraft.ledger_schema', current_schema(), true);

-- Every check on an application role; see the header. Raises 0P000 on the first problem found.
CREATE FUNCTION ledger_check_app_role(app_role name, ledger_schema name) RETURNS void
    LANGUAGE plpgsql
AS $$
DECLARE
    journals text := format('%I.ledger_journals', ledger_schema);
    postings text := format('%I.ledger_postings', ledger_schema);
    pending  text := format('%I.ledger_balance_pending', ledger_schema);
    -- The role's oid by its exact name: a cast through text would fold a mixed-case name.
    app_oid  oid  := (SELECT r.oid FROM pg_roles AS r WHERE r.rolname = app_role);
    -- MAINTAIN (VACUUM FULL, CLUSTER, REINDEX, LOCK TABLE: ACCESS EXCLUSIVE locks that would
    -- block the ledger) exists from Postgres 17; naming it on an older server is an error.
    has_maintain boolean := current_setting('server_version_num')::int >= 170000;
    problem  text;
BEGIN
    IF EXISTS (SELECT FROM pg_roles
                WHERE rolname = app_role
                  AND (rolcanlogin OR rolsuper OR rolcreaterole OR rolcreatedb
                       OR rolreplication OR rolbypassrls)) THEN
        problem := 'has a privileged attribute (it must be NOLOGIN NOSUPERUSER NOCREATEROLE '
                   'NOCREATEDB NOREPLICATION NOBYPASSRLS)';
    ELSIF EXISTS (SELECT FROM pg_roles WHERE rolname = 'erpcraft_owner')
          AND pg_has_role(app_role, 'erpcraft_owner', 'MEMBER') THEN
        problem := 'can act as erpcraft_owner';
    ELSIF EXISTS (SELECT FROM pg_auth_members AS m
                   WHERE m.member = app_oid AND m.admin_option) THEN
        problem := 'holds ADMIN OPTION on another role';
    ELSIF pg_has_role(app_role, 'pg_write_all_data', 'MEMBER') THEN
        problem := 'is a member of pg_write_all_data';
    ELSIF EXISTS (SELECT FROM pg_auth_members AS m
                   WHERE m.member = app_oid) THEN
        problem := 'is a member of another role (it may be joined, but must join nothing)';
    ELSIF EXISTS (
        SELECT FROM (
            SELECT d.datdba AS owner FROM pg_database AS d WHERE d.datname = current_database()
            UNION
            SELECT n.nspowner FROM pg_namespace AS n WHERE n.nspname = ledger_schema
            UNION
            SELECT c.relowner FROM pg_class AS c
              JOIN pg_namespace AS n ON n.oid = c.relnamespace
             WHERE n.nspname = ledger_schema AND c.relname LIKE 'ledger\_%'
            UNION
            SELECT p.proowner FROM pg_proc AS p
              JOIN pg_namespace AS n ON n.oid = p.pronamespace
             WHERE n.nspname = ledger_schema AND p.proname LIKE 'ledger\_%'
        ) AS owners
         WHERE pg_has_role(app_role, owners.owner, 'MEMBER')) THEN
        problem := 'owns, or can act as the owner of, the database, the ledger schema or a '
                   'ledger object';
    ELSIF has_parameter_privilege(app_role, 'session_replication_role', 'SET')
          OR has_parameter_privilege(app_role, 'session_replication_role', 'ALTER SYSTEM') THEN
        problem := 'may set session_replication_role, which switches the ledger triggers off';
    ELSIF has_table_privilege(app_role, journals, 'UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')
          OR has_table_privilege(app_role, postings,
                                 'UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER') THEN
        problem := 'holds more than SELECT and INSERT on a ledger table';
    ELSIF has_any_column_privilege(app_role, journals, 'UPDATE, REFERENCES')
          OR has_any_column_privilege(app_role, postings, 'UPDATE, REFERENCES') THEN
        problem := 'holds UPDATE or REFERENCES on a column of a ledger table';
    ELSIF has_table_privilege(app_role, pending,
                              'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER') THEN
        problem := 'holds a privilege on ledger_balance_pending, and could clear its own marks';
    ELSIF has_any_column_privilege(app_role, pending, 'SELECT, INSERT, UPDATE, REFERENCES') THEN
        problem := 'holds a column privilege on ledger_balance_pending, and could move its own '
                   'marks';
    ELSIF has_database_privilege(app_role, current_database(), 'TEMPORARY') THEN
        problem := 'may create temporary tables';
    ELSIF has_schema_privilege(app_role, ledger_schema, 'CREATE') THEN
        problem := 'may create objects in the ledger schema';
    END IF;
    -- Checked last and apart: has_table_privilege rejects 'MAINTAIN' before Postgres 17.
    IF problem IS NULL AND has_maintain THEN
        IF has_table_privilege(app_role, journals, 'MAINTAIN')
           OR has_table_privilege(app_role, postings, 'MAINTAIN')
           OR has_table_privilege(app_role, pending, 'MAINTAIN') THEN
            problem := 'holds MAINTAIN on a ledger table, and could lock the ledger';
        END IF;
    END IF;

    IF problem IS NOT NULL THEN
        RAISE EXCEPTION USING
            ERRCODE = 'invalid_role_specification',
            MESSAGE = format('role %s %s', app_role, problem),
            HINT = 'The application role may only read and append to the ledger. Fix the role, '
                   'or give this environment its own cluster.';
    END IF;
END;
$$;

-- Creates the roles if missing and checks the owner and the runner (the application role is
-- checked at the end, on its effective privileges).
DO $$
DECLARE
    role_name text;
BEGIN
    FOREACH role_name IN ARRAY ARRAY['erpcraft_owner', 'erpcraft_app'] LOOP
        IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = role_name) THEN
            BEGIN
                EXECUTE format('CREATE ROLE %I NOLOGIN', role_name);
            EXCEPTION WHEN duplicate_object OR unique_violation THEN
                -- Created by a concurrent migration in another database of this cluster.
                NULL;
            END;
        END IF;
    END LOOP;

    IF EXISTS (SELECT FROM pg_roles
                WHERE rolname = 'erpcraft_owner'
                  AND (rolcanlogin OR rolsuper OR rolcreaterole OR rolcreatedb
                       OR rolreplication OR rolbypassrls)) THEN
        RAISE EXCEPTION USING
            ERRCODE = 'invalid_role_specification',
            MESSAGE = 'role erpcraft_owner exists with a privileged attribute',
            HINT = 'erpcraft_owner must be NOLOGIN NOSUPERUSER NOCREATEROLE NOCREATEDB '
                   'NOREPLICATION NOBYPASSRLS. Fix the role, '
                   'or give this environment its own cluster.';
    END IF;
    IF EXISTS (SELECT FROM pg_auth_members AS m
                WHERE m.roleid = 'erpcraft_owner'::regrole
                  AND m.member <> (SELECT r.oid FROM pg_roles AS r
                                    WHERE r.rolname = current_user)) THEN
        RAISE EXCEPTION USING
            ERRCODE = 'invalid_role_specification',
            MESSAGE = 'role erpcraft_owner has members other than the migration runner',
            HINT = 'Only the role that runs migrations may be a member of erpcraft_owner.';
    END IF;
    -- ALTER ... OWNER TO and SET ROLE need the runner to be able to act as the new owner. If this
    -- run created erpcraft_owner, the failure rolls that back, hence "create it if absent".
    IF NOT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)
       AND NOT pg_has_role(current_user, 'erpcraft_owner', 'SET') THEN
        RAISE EXCEPTION USING
            ERRCODE = 'insufficient_privilege',
            MESSAGE = format('migration runner %s cannot act as erpcraft_owner', current_user),
            HINT = format('As a superuser: CREATE ROLE erpcraft_owner NOLOGIN (if it does not '
                          'exist yet); GRANT erpcraft_owner TO %I WITH SET TRUE; then run the '
                          'migrations again.', current_user);
    END IF;
END;
$$;

-- Postgres requires a new owner to have CREATE on the object's schema, and the owner needs USAGE
-- to reach its objects under SET ROLE below. A GRANT by a runner that does not own the schema
-- only warns, so check it took.
DO $$
DECLARE
    ledger_schema text := current_setting('erpcraft.ledger_schema');
BEGIN
    EXECUTE format('GRANT USAGE, CREATE ON SCHEMA %I TO erpcraft_owner', ledger_schema);
    IF NOT has_schema_privilege('erpcraft_owner', ledger_schema, 'USAGE')
       OR NOT has_schema_privilege('erpcraft_owner', ledger_schema, 'CREATE') THEN
        RAISE EXCEPTION USING
            ERRCODE = 'insufficient_privilege',
            MESSAGE = format('erpcraft_owner lacks USAGE or CREATE on schema %s', ledger_schema),
            HINT = 'Run this migration as the schema owner or a superuser.';
    END IF;
END;
$$;

-- The owner holds every ledger object, so it alone can change or disable the guards: the tables
-- (their identity sequences follow them), the trigger functions, the role check, and the pending
-- table and trigger function of 20261210090000_ledger_balance_once_per_journal.sql, which always
-- runs before this file (its timestamp sorts first, and it merged first). Run as the runner, who
-- owns the objects until now.
DO $$
DECLARE
    ledger_schema text := current_setting('erpcraft.ledger_schema');
    object_name   text;
BEGIN
    FOREACH object_name IN ARRAY
        ARRAY['ledger_journals', 'ledger_postings', 'ledger_balance_pending']
    LOOP
        EXECUTE format('ALTER TABLE %I.%I OWNER TO erpcraft_owner', ledger_schema, object_name);
    END LOOP;
    FOREACH object_name IN ARRAY ARRAY[
        'ledger_postings_check_balanced()',
        'ledger_refuse_change()',
        'ledger_postings_mark_pending()',
        'ledger_check_app_role(name, name)'
    ]
    LOOP
        EXECUTE format('ALTER FUNCTION %I.%s OWNER TO erpcraft_owner', ledger_schema, object_name);
    END LOOP;
END;
$$;

-- From here until RESET ROLE, only what the owner of the ledger objects may do, done as the owner:
-- the runner may hold erpcraft_owner WITH INHERIT FALSE, and no longer owns these objects.
SET ROLE erpcraft_owner;

-- The application: read and append, nothing else. No UPDATE, DELETE or TRUNCATE (the triggers
-- would refuse them anyway), no TRIGGER, no REFERENCES, and never ownership.
DO $$
DECLARE
    ledger_schema text := current_setting('erpcraft.ledger_schema');
    table_name    text;
BEGIN
    FOREACH table_name IN ARRAY ARRAY['ledger_journals', 'ledger_postings'] LOOP
        EXECUTE format('REVOKE ALL ON %I.%I FROM erpcraft_app', ledger_schema, table_name);
        EXECUTE format('GRANT SELECT, INSERT ON %I.%I TO erpcraft_app', ledger_schema, table_name);
    END LOOP;
END;
$$;

-- Temporary tables: an unpinned search_path searches pg_temp first, so a session that can create a
-- temporary table called ledger_postings could make an unqualified reference read it instead of
-- the ledger. Two independent defences:
--   1. (below, as the runner) nobody gets TEMPORARY on this database through PUBLIC, and
--      erpcraft_app is never granted it; CREATE on the ledger schema is not open to PUBLIC either
--      (already so on Postgres 15 and later; harmless to repeat).
--   2. the trigger functions run with an explicit search_path, pg_catalog first, the ledger
--      schema, pg_temp last, so even a role that is granted TEMPORARY cannot shadow a ledger table.
--      Their bodies are unchanged (ALTER FUNCTION, not CREATE OR REPLACE); with the path pinned,
--      their unqualified table names can only resolve to the ledger schema. The once-per-journal
--      migration's functions, already pinned by it, are pinned again here, to the same path.
DO $$
DECLARE
    ledger_schema text := current_setting('erpcraft.ledger_schema');
    function_name text;
BEGIN
    FOREACH function_name IN ARRAY ARRAY[
        'ledger_postings_check_balanced()',
        'ledger_refuse_change()',
        'ledger_postings_mark_pending()',
        'ledger_check_app_role(name, name)'
    ]
    LOOP
        EXECUTE format('ALTER FUNCTION %1$I.%2$s SET search_path = pg_catalog, %1$I, pg_temp',
                       ledger_schema, function_name);
    END LOOP;
END;
$$;

-- Back to the runner, who owns the database and the schema (and records this migration).
RESET ROLE;

DO $$
DECLARE
    ledger_schema text := current_setting('erpcraft.ledger_schema');
BEGIN
    -- The ledger tables live in the schema this migration runs in; the application needs to see it.
    EXECUTE format('GRANT USAGE ON SCHEMA %I TO erpcraft_app', ledger_schema);
    EXECUTE format('REVOKE TEMPORARY ON DATABASE %I FROM PUBLIC', current_database());
    EXECUTE format('REVOKE CREATE ON SCHEMA %I FROM PUBLIC', ledger_schema);
    -- A REVOKE by a runner that neither owns the object nor is a superuser only warns and changes
    -- nothing, so check the result. A NULL ACL means the defaults, which give PUBLIC TEMPORARY on
    -- a database, hence acldefault.
    IF EXISTS (SELECT FROM pg_database AS d,
                           aclexplode(coalesce(d.datacl, acldefault('d', d.datdba))) AS a
                WHERE d.datname = current_database()
                  AND a.grantee = 0 AND a.privilege_type = 'TEMPORARY') THEN
        RAISE EXCEPTION USING
            ERRCODE = 'insufficient_privilege',
            MESSAGE = format('TEMPORARY on database %s is still granted to PUBLIC',
                             current_database()),
            HINT = 'Run this migration as the database owner or a superuser.';
    END IF;
    IF EXISTS (SELECT FROM pg_namespace AS n,
                           aclexplode(coalesce(n.nspacl, acldefault('n', n.nspowner))) AS a
                WHERE n.nspname = ledger_schema
                  AND a.grantee = 0 AND a.privilege_type = 'CREATE') THEN
        RAISE EXCEPTION USING
            ERRCODE = 'insufficient_privilege',
            MESSAGE = format('CREATE on schema %s is still granted to PUBLIC', ledger_schema),
            HINT = 'Run this migration as the schema owner or a superuser.';
    END IF;

    -- Last, on the effective privileges after every grant above.
    EXECUTE format('SELECT %I.ledger_check_app_role(%L, %L)',
                   ledger_schema, 'erpcraft_app', ledger_schema);
END;
$$;
