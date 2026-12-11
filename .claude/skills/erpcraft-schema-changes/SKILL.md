---
name: erpcraft-schema-changes
description: "Use when an ERPCraft change alters the database schema, adds or changes a record type, a field or a constraint, or changes what stored data means: migrations, record-type definitions and keeping old data readable."
---

# Schema changes and migrations

Stored books outlive every version of ERPCraft. A change to what is stored must keep existing data valid and meaningful.

## Migrations
- Each schema change is a new migration file; never edit a migration that is already on `develop` or `main`.
- A migration moves existing data forward in the same step: a new required field gets its value for every existing row, or it is not required.
- Migrations run in one transaction where Postgres allows it, and are tested on a database that holds data from before the change.
- While no database holds real books, a migration may add and validate a constraint in one step. From the first real books on (the parallel period before release counts), a constraint on a table that can be large, the ledger tables above all, is added without a scan that holds a lock against postings:
  - `CHECK` and `FOREIGN KEY`: add it `NOT VALID`, then `VALIDATE CONSTRAINT` in a later migration.
  - `UNIQUE` and `PRIMARY KEY` (Postgres has no `NOT VALID` for these): build the unique index with `CREATE UNIQUE INDEX CONCURRENTLY` in a migration of its own that runs outside a transaction (sqlx: `-- no-transaction` as its first line, with the SPDX header on the second, which `scripts/check-spdx.sh` accepts: it reads a file's first three lines), check the index is valid, then attach it in a later migration with `ADD CONSTRAINT ... UNIQUE USING INDEX`, or `PRIMARY KEY USING INDEX` for a primary key.
    - Give the index a name nothing else uses, and do not write `IF NOT EXISTS`: it would pass over any index of that name without comparing it, and the constraint would then be attached to the wrong one. If a run stopped after the index was built but before sqlx recorded the migration, the retry fails on the name. Stop and look at the index (`indisvalid`, its definition in `pg_indexes`, and where it came from). Drop it concurrently and run again only when it is this migration's own leftover; an index you cannot place is someone's uniqueness rule, so leave it and choose another name.
    - A build that fails (duplicate values, say) leaves an invalid index behind under the same name: find it (`indisvalid` is false in `pg_index`), `DROP INDEX CONCURRENTLY` it, correct the data, and only then build again.
    - A primary key on a column that can be null makes Postgres set it `NOT NULL`, which scans the table under a lock that stops everything. First add `CHECK (column IS NOT NULL) NOT VALID` and validate it in a later migration, as for any `CHECK`; Postgres then skips the scan when the key is attached.
- Two pull requests that each add a migration must not conflict: name files by timestamp and topic, never by a hand-picked sequence number.

## Ledger tables
- Ledger tables are insert-only: no migration rewrites or deletes ledger rows. A change of meaning is a new column or table plus a documented reading rule for old rows.
- The balance trigger and the closed-period guard (`docs/plan.md`, layer 5) stay in force through every migration; a migration that needs to disable one is refused.

## Record types
- Record-type definitions (`erpcraft-meta`) generate migrations, API routes and list/form descriptions; change the definition, not the generated output.
- A field ported from an ERPNext record type is described in the port issue in our words; generated files carry the licence of the definition they came from.
