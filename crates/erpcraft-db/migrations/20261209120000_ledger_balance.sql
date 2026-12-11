-- SPDX-License-Identifier: AGPL-3.0-only
-- The ledger tables and the two guards Postgres keeps on them whatever the application does
-- (docs/plan.md, "5. The database as the last line"):
--   1. every journal balances at COMMIT: for each currency, its postings' signed amounts sum
--      to zero (the same definition as the Lean model and the kernel's `post`);
--   2. ledger rows are insert-only: UPDATE, DELETE and TRUNCATE are refused by trigger.
--      Corrections are reversing journals.
--
-- Roles: the application role must not own these tables (an owner can disable triggers) and is
-- granted only SELECT and INSERT on them, never UPDATE, DELETE or TRUNCATE:
--   GRANT SELECT, INSERT ON ledger_journals, ledger_postings TO <app role>;
-- No migration may drop or disable these triggers (.claude/skills/erpcraft-schema-changes).

-- Multi-tenant and multi-company from the first table (docs/plan.md, rule 4): every journal
-- belongs to one tenant and one of its companies, and its postings carry the same pair, tied to
-- the journal by a composite foreign key so a line can never land in another company's journal.
-- The rows are insert-only, so these columns can never be filled in later: they are required
-- now. They become foreign keys to the tenant and company tables when those exist.

-- A journal: one posting event of one company. Its lines are in ledger_postings.
CREATE TABLE ledger_journals (
    id          bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tenant_id   bigint      NOT NULL,
    company_id  bigint      NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    -- The target of the postings' composite foreign key.
    UNIQUE (tenant_id, company_id, id)
);

-- One posting line, matching the kernel's `Posting { account, currency, amount }`.
-- amount is signed, in the currency's minor units (ISO 4217 scale): debit positive, credit
-- negative. numeric(39,0) holds every i128, and the CHECK keeps it inside i128 so the kernel can
-- always read back what is stored. Never floating point.
CREATE TABLE ledger_postings (
    id         bigint        GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    tenant_id  bigint        NOT NULL,
    company_id bigint        NOT NULL,
    journal_id bigint        NOT NULL,
    account_id bigint        NOT NULL,
    -- ISO 4217 numeric code, e.g. 840 for USD, 978 for EUR.
    currency   smallint      NOT NULL CHECK (currency BETWEEN 1 AND 999),
    amount     numeric(39,0) NOT NULL CHECK (
        amount BETWEEN -170141183460469231731687303715884105728
                   AND  170141183460469231731687303715884105727
    ),
    -- A posting belongs to its journal's tenant and company, never another's.
    FOREIGN KEY (tenant_id, company_id, journal_id)
        REFERENCES ledger_journals (tenant_id, company_id, id)
);

-- The balance check reads a journal's postings by currency.
CREATE INDEX ledger_postings_journal_currency ON ledger_postings (journal_id, currency);

-- Raises check_violation (23514) when the journal of the inserted posting does not sum to zero
-- in some currency. Runs at COMMIT (see the trigger below), when every line of the journal is in.
CREATE FUNCTION ledger_postings_check_balanced() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path FROM CURRENT
AS $$
DECLARE
    unbalanced record;
BEGIN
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

-- Deferred, so a journal may be inserted line by line and is checked once whole, at COMMIT.
-- SET CONSTRAINTS ... IMMEDIATE can only make it check sooner, never skip it.
CREATE CONSTRAINT TRIGGER ledger_postings_balanced
    AFTER INSERT ON ledger_postings
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW
    EXECUTE FUNCTION ledger_postings_check_balanced();

-- Raises restrict_violation (23001) for any UPDATE, DELETE or TRUNCATE of a ledger table.
CREATE FUNCTION ledger_refuse_change() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path FROM CURRENT
AS $$
BEGIN
    RAISE EXCEPTION USING
        ERRCODE = 'restrict_violation',
        TABLE = TG_TABLE_NAME,
        MESSAGE = format('%s is insert-only: %s refused', TG_TABLE_NAME, TG_OP),
        HINT = 'Correct a journal by posting a reversing journal.';
END;
$$;

-- Statement-level, so the change is refused even when it would match no rows.
CREATE TRIGGER ledger_journals_insert_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON ledger_journals
    FOR EACH STATEMENT
    EXECUTE FUNCTION ledger_refuse_change();

CREATE TRIGGER ledger_postings_insert_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON ledger_postings
    FOR EACH STATEMENT
    EXECUTE FUNCTION ledger_refuse_change();

REVOKE UPDATE, DELETE, TRUNCATE ON ledger_journals, ledger_postings FROM PUBLIC;
