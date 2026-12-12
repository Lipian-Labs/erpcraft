-- SPDX-License-Identifier: AGPL-3.0-only
-- The change feed's order (#14): erpcraft-server's WebSocket tells users which records changed,
-- reading the audit log (`20261215090000_audit_log.sql`), whose rows every write through the API
-- already inserts in its own transaction. Written new.
--
-- Why a transaction id: `audit_log.id` is an identity, handed out when a row is inserted, not when
-- its transaction commits. A transaction that inserted id 10 may commit after one that inserted
-- id 11, so a reader that remembers "everything up to id 11" would never see id 10. Instead:
--
-- - `txid` is the id of the transaction that inserted the row (`pg_current_xact_id()`, an `xid8`,
--   which never wraps). The feed orders rows by `(txid, id)`.
-- - The feed releases a row only when `txid < pg_snapshot_xmin(pg_current_snapshot())`: every
--   transaction with a smaller id has then ended, committed or not, so no row can ever appear
--   before a released one. A reader that remembers the last `(txid, id)` it released misses
--   nothing and never reads a row twice. A long-running transaction anywhere in the cluster
--   holds rows back (delays them, never loses them).
-- - `audit_log_feed` is the index for that order.
-- - `audit_log_notify_feed` sends `pg_notify('erpcraft_changes', '')` once per inserting
--   statement; Postgres delivers notifications when the transaction commits (and drops them if
--   it rolls back), so readers wake when there is something new. The payload is empty: the
--   readers read the table, which carries the permissions; a notification carries nothing a
--   listener could not see anyway.
--
-- Existing rows: `ADD COLUMN` with a volatile default rewrites the table (an `ALTER TABLE`, not
-- an `UPDATE`, so the insert-only trigger does not fire) and evaluates the default for each
-- existing row in this migration's transaction, so every row written before it gets this
-- migration's transaction id. That is fine: they keep their order among themselves by `id`, every
-- row inserted after this migration commits has a larger `txid` (or is held back until its older
-- transaction ends), and the feed starts from the newest released row anyway. The rewrite holds
-- an exclusive lock on `audit_log` while it runs; no database holds real books yet.
--
-- Grants: the application role keeps INSERT on the columns `20261215090000_audit_log.sql` names
-- and no others, so it can't set `txid` (the default always applies); its table-wide SELECT
-- covers the new column. The check at the end fails the migration otherwise.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE audit_log ADD COLUMN txid xid8 NOT NULL DEFAULT pg_current_xact_id();

-- The feed's order: released rows after a position, and the newest released row.
CREATE INDEX audit_log_feed ON audit_log (txid, id);

-- Notifies the change feed's readers on `erpcraft_changes` once per inserting statement.
CREATE FUNCTION audit_log_notify_feed() RETURNS trigger
    LANGUAGE plpgsql
AS $$
BEGIN
    PERFORM pg_notify('erpcraft_changes', '');
    RETURN NULL;
END;
$$;

-- The function runs with a search path pinned to pg_catalog, this schema, then pg_temp last
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.audit_log_notify_feed() '
        'SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

CREATE TRIGGER audit_log_notify_feed
    AFTER INSERT ON audit_log
    FOR EACH STATEMENT
    EXECUTE FUNCTION audit_log_notify_feed();

-- The application may not set the transaction id, and may still read it.
DO $$
BEGIN
    IF has_column_privilege('erpcraft_app', 'audit_log', 'txid', 'INSERT')
       OR has_column_privilege('erpcraft_app', 'audit_log', 'txid', 'UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may set audit_log.txid; only the database may';
    END IF;
    IF NOT has_column_privilege('erpcraft_app', 'audit_log', 'txid', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app can''t read audit_log.txid';
    END IF;
END
$$;

RESET ROLE;
