-- SPDX-License-Identifier: GPL-3.0-only
-- Changes Company's table, generated from erpcraft-core's Company definition, ported from ERPNext
-- (erpnext/setup/doctype/company/company.json, erpnext/setup/doctype/company/company.py),
-- Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
-- Modified by the ERPCraft contributors: translated to Rust and generated as SQL, 2026-12-12.
--
-- A company's abbreviation is at most 10 characters (#45): the most a numbering series takes from
-- it (`erpcraft_meta::naming::MAX_ABBR_LENGTH`), so every company can be named by an `ABBR`
-- series. Company's `abbr` field is now defined with that length (`ABBR_FIELD_LENGTH`), and its
-- column becomes `VARCHAR(10)`, as `create_tables` writes it; `tests/schema_drift.rs` checks the
-- result in the catalogue.
--
-- - `erpcraft_meta::alter_tables` writes a shorter data field as `TYPE VARCHAR(10) USING
--   left("abbr", 10)`, which would cut a longer abbreviation down without a word. Nothing is
--   cut here: the migration stops first and says how many companies have a longer one, and a
--   person chooses each new abbreviation (it is in account and warehouse names, and it must stay
--   unique in the tenant). The type change then needs no `USING`: every value already fits.
-- - Lengths are counted in characters (`char_length`), as `VARCHAR(n)` counts them.
-- - Owned by `erpcraft_owner`, like everything else (`20261210100000_ledger_roles.sql`); the
--   grants on `company` are kept by the type change.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

DO $$
DECLARE
    too_long bigint;
BEGIN
    SELECT count(*) INTO too_long FROM "company" WHERE char_length("abbr") > 10;
    IF too_long > 0 THEN
        RAISE EXCEPTION
            '% companies have an abbreviation longer than 10 characters, the most a numbering series takes',
            too_long
            USING HINT = 'List them with SELECT tenant_id, id, name, abbr FROM company WHERE '
                'char_length(abbr) > 10. As erpcraft_owner, give each an abbreviation of at most '
                '10 characters, unique in its tenant, then migrate again.';
    END IF;
END
$$;

ALTER TABLE "company" ALTER COLUMN "abbr" TYPE VARCHAR(10);

RESET ROLE;
