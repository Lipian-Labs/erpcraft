-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Numbering series (#63): the counters behind record names such as `SINV-2026-00042`.
--
-- - `numbering_series` holds one counter per tenant, series pattern (as written, say
--   `SINV-.YYYY.-.#####`) and prefix (the pattern filled in up to the number, say `SINV-2026-`),
--   as `erpcraft_meta::naming` writes them. It is not a record type, so it stays out of
--   `erpcraft_core::platform_schema` and the generated tables.
-- - Series are gap-free (`docs/plan.md`, "The database as the last line"). `numbering_series_next`
--   takes the next number with one statement, `INSERT ... ON CONFLICT ... DO UPDATE SET current =
--   current + 1 RETURNING current`, in the caller's transaction, the one that inserts the record.
--   The row stays locked until that transaction ends, so a transaction that rolls back (or a
--   savepoint rolled back) gives its number back, and the next caller gets it. The cost is that
--   two transactions numbering under the same tenant, pattern and prefix wait for each other;
--   that is accepted. At READ COMMITTED the second waits and then takes the next number; at
--   REPEATABLE READ or SERIALIZABLE (postings) it fails with 40001 and is retried, as every
--   posting is. This is what ERPNext's Series table does.
-- - The counter never wraps: `current` is a BIGINT with `CHECK (current >= 0)`, and `current + 1`
--   past 9223372036854775807 fails with 22003 (numeric_value_out_of_range) instead.
-- - The application cannot set a counter backwards, or anywhere: it may read the table and call
--   the function, nothing else. The function is SECURITY DEFINER, owned by `erpcraft_owner`, with
--   its search path pinned to this schema then pg_temp, as the currencies migration does for its
--   functions (`20261210090000_ledger_balance_once_per_journal.sql` explains why). Column
--   privileges were the other choice: UPDATE on `current` alone would still let the application
--   write any value, which a CHECK cannot tell from a step.
-- - Owned by `erpcraft_owner`, like everything else (`20261210100000_ledger_roles.sql`).

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE numbering_series (
    tenant_id bigint       NOT NULL REFERENCES tenants (id),
    series    varchar(140) NOT NULL CHECK (series <> ''),
    prefix    varchar(140) NOT NULL,
    current   bigint       NOT NULL CHECK (current >= 0),
    PRIMARY KEY (tenant_id, series, prefix)
);

-- The next number of `tenant`'s series `series_pattern` under `series_prefix`: 1 for a new
-- prefix, one more than the last otherwise. Holds the counter's row lock until the caller's
-- transaction ends.
CREATE FUNCTION numbering_series_next(tenant bigint, series_pattern text, series_prefix text)
    RETURNS bigint
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        INSERT INTO numbering_series AS s (tenant_id, series, prefix, current)
        VALUES (tenant, series_pattern, series_prefix, 1)
        ON CONFLICT (tenant_id, series, prefix)
        DO UPDATE SET current = s.current + 1
        RETURNING s.current
    $$;

DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.numbering_series_next(bigint, text, text) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON numbering_series FROM erpcraft_app, PUBLIC;
GRANT SELECT ON numbering_series TO erpcraft_app;
REVOKE ALL ON FUNCTION numbering_series_next(bigint, text, text) FROM erpcraft_app, PUBLIC;
GRANT EXECUTE ON FUNCTION numbering_series_next(bigint, text, text) TO erpcraft_app;

RESET ROLE;
