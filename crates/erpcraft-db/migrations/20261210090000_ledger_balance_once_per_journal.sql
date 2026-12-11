-- SPDX-License-Identifier: AGPL-3.0-only
-- Checks each journal's balance once per transaction instead of once per posting (issue #43).
--
-- Before: `ledger_postings_balanced` is a deferred constraint trigger FOR EACH ROW, and every
-- firing summed all postings of its journal, so a journal of n postings cost n sums of n rows at
-- COMMIT: O(n^2). Constraint triggers must be FOR EACH ROW and cannot have transition tables, so
-- the check cannot simply become one deferred statement-level trigger.
--
-- After: a "pending" set of (transaction, journal) pairs that only the trigger functions can touch.
--   1. `ledger_postings_balance_pending`, a plain (not deferred) AFTER INSERT row trigger, adds
--      (pg_current_xact_id(), journal_id) to `ledger_balance_pending` for every posting inserted
--      (ON CONFLICT DO NOTHING: one index probe per row, one write per journal). AFTER, not
--      BEFORE, so it fires only for rows really inserted: a row skipped by
--      INSERT ... ON CONFLICT DO NOTHING queues no balance check, and now leaves no pair either.
--   2. `ledger_postings_balanced`, the same deferred constraint trigger as before, now first
--      deletes its journal's pending pair. Only the firing that finds and deletes the pair sums the
--      journal; the journal's other firings in the same batch find nothing and return. So each
--      journal is summed once per batch of firings: O(n) for a journal of n postings, plus O(log n)
--      per row for the two index probes. That holds in the default DEFERRED mode, where all the
--      pairs are written at the end of each statement and all the checks run at COMMIT. Under
--      SET CONSTRAINTS ... IMMEDIATE the two triggers fire row by row, interleaved, at the end of
--      each statement, so each row re-adds the pair and its check sums the journal again: still
--      correct, but one sum per row of that statement, as before this migration.
--
-- Why every touched journal is still checked:
--   - Every inserted posting queues its own deferred event (Postgres's trigger queue; the session
--     cannot drop it, SET CONSTRAINTS ... IMMEDIATE only fires it sooner) and, in its marking
--     trigger, (re-)adds its journal's pending pair. Both are AFTER INSERT row triggers of the same
--     row, and Postgres fires a row's AFTER triggers in name order: ledger_postings_balance_pending
--     sorts before ledger_postings_balanced ('_' < 'd'), so the pair exists when the row's check
--     fires, whatever the constraint mode. (In DEFERRED mode the marking trigger fires at the end
--     of the statement, long before the check at COMMIT.) A rename must keep that order.
--   - The pair is deleted only by a firing that then sums the whole journal as it stands. A posting
--     inserted after that sum (possible only when SET CONSTRAINTS ... IMMEDIATE fired the checks
--     early) re-adds the pair, so its own event checks the journal again. The SET CONSTRAINTS
--     behaviour of the old trigger is therefore kept exactly: IMMEDIATE checks at the end of each
--     statement, DEFERRED at COMMIT, and nothing can make the check be skipped.
--   - A rolled-back savepoint removes its postings, their events and their pending pairs together.
--   - The key is the 64-bit transaction id (xid8), which never repeats, so concurrent transactions
--     never share a pair and a pair left behind can never stand in for a later transaction's.
--     Every pair is written for a really inserted row whose own check deletes it, so none is left
--     behind after COMMIT.
--
-- Why SECURITY DEFINER: the triggers fire as whoever inserts the posting, i.e. the application
-- role. If that role could write ledger_balance_pending (the alternative to SECURITY DEFINER), a
-- buggy or hostile caller could delete its own pending pair before COMMIT and skip the check; the
-- same goes for any marker the session can reach (a temporary table, a transaction-local
-- setting). So `ledger_balance_pending` grants nothing to anyone, and the two trigger functions
-- are SECURITY DEFINER so they reach it as its owner. EXECUTE is revoked from PUBLIC: Postgres
-- does not check EXECUTE when it fires a trigger, and a trigger function cannot be called
-- directly anyway.
--
-- Owner: the new table and functions belong to the role that owns ledger_postings. Until the
-- roles migration (issue #44) runs, that is the migration runner, which created the ledger tables;
-- after it, erpcraft_owner. The DO block at the end hands the new objects to ledger_postings'
-- current owner, so whichever of the two migrations is applied first, everything ends up owned by
-- the same role, never by the application.
--
-- search_path: both functions run with `pg_catalog, <the ledger tables' schema>, pg_temp`, set
-- explicitly at the end of this file from current_schema(), the schema the ledger migration
-- created the tables in. pg_temp is searched first unless it is named, so with the old
-- `SET search_path FROM CURRENT` ("$user", public) a session could create a temporary table called
-- ledger_postings and the check would sum that one instead. Naming pg_catalog first and pg_temp
-- last closes that, which matters doubly for SECURITY DEFINER functions.

-- The balance trigger stays in force throughout (.claude/skills/erpcraft-schema-changes): it is not
-- dropped or disabled, only its function's body is replaced, inside this migration's transaction.
-- The error is unchanged: check_violation (23514), constraint ledger_postings_balanced, the same
-- message and hint.

-- Journals that got a posting in a running transaction and have not been summed since.
-- Rows live only until their transaction's check deletes them.
CREATE TABLE ledger_balance_pending (
    xact_id    xid8   NOT NULL,
    journal_id bigint NOT NULL,
    PRIMARY KEY (xact_id, journal_id)
);

REVOKE ALL ON ledger_balance_pending FROM PUBLIC;

-- Marks the posting's journal as needing a balance check in this transaction.
CREATE FUNCTION ledger_postings_mark_pending() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
AS $$
BEGIN
    INSERT INTO ledger_balance_pending (xact_id, journal_id)
    VALUES (pg_current_xact_id(), NEW.journal_id)
    ON CONFLICT DO NOTHING;
    RETURN NULL;
END;
$$;

-- Raises check_violation (23514) when the journal of the inserted posting does not sum to zero
-- in some currency. Sums the journal only if it is still pending in this transaction, i.e. no
-- firing has summed it since its last posting was inserted.
CREATE OR REPLACE FUNCTION ledger_postings_check_balanced() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
AS $$
DECLARE
    unbalanced record;
BEGIN
    DELETE FROM ledger_balance_pending
     WHERE xact_id = pg_current_xact_id()
       AND journal_id = NEW.journal_id;
    IF NOT FOUND THEN
        -- Already summed, after every posting inserted so far: nothing new to check.
        RETURN NULL;
    END IF;

    SELECT p.currency, sum(p.amount) AS total
      INTO unbalanced
      FROM ledger_postings AS p
     WHERE p.journal_id = NEW.journal_id
     GROUP BY p.currency
    HAVING sum(p.amount) <> 0
     ORDER BY p.currency
     LIMIT 1;

    IF FOUND THEN
        RAISE EXCEPTION USING
            ERRCODE = 'check_violation',
            CONSTRAINT = 'ledger_postings_balanced',
            TABLE = 'ledger_postings',
            MESSAGE = format(
                'journal %s does not balance: its postings in currency %s sum to %s, not 0',
                NEW.journal_id, unbalanced.currency, unbalanced.total),
            HINT = 'Every journal must sum to zero in each currency.';
    END IF;
    RETURN NULL;
END;
$$;

-- AFTER, so only rows really inserted are marked; named to sort before ledger_postings_balanced,
-- so the pair is in place before the row's check fires in any constraint mode (see the header).
CREATE TRIGGER ledger_postings_balance_pending
    AFTER INSERT ON ledger_postings
    FOR EACH ROW
    EXECUTE FUNCTION ledger_postings_mark_pending();

REVOKE ALL ON FUNCTION ledger_postings_mark_pending() FROM PUBLIC;
REVOKE ALL ON FUNCTION ledger_postings_check_balanced() FROM PUBLIC;

-- Pins both SECURITY DEFINER functions' search_path to the ledger tables' schema (see the header),
-- and gives the new objects to whoever owns ledger_postings: the migration runner, or
-- erpcraft_owner if the roles migration has already run.
DO $$
DECLARE
    ledger_schema text := current_schema();
    ledger_owner  text;
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.ledger_postings_mark_pending() SET search_path = pg_catalog, %1$I, pg_temp',
        ledger_schema);
    EXECUTE format(
        'ALTER FUNCTION %1$I.ledger_postings_check_balanced() SET search_path = pg_catalog, %1$I, pg_temp',
        ledger_schema);

    SELECT pg_get_userbyid(c.relowner) INTO ledger_owner
      FROM pg_class AS c
     WHERE c.oid = format('%I.ledger_postings', ledger_schema)::regclass;
    IF ledger_owner <> current_user THEN
        EXECUTE format('ALTER TABLE %I.ledger_balance_pending OWNER TO %I', ledger_schema, ledger_owner);
        EXECUTE format('ALTER FUNCTION %I.ledger_postings_mark_pending() OWNER TO %I',
                       ledger_schema, ledger_owner);
        EXECUTE format('ALTER FUNCTION %I.ledger_postings_check_balanced() OWNER TO %I',
                       ledger_schema, ledger_owner);
    END IF;
END;
$$;
