# erpcraft-meta

The record-type engine (prototype). A record type (company, account, mode of payment) is described once as data; this crate checks a set of them against each other and generates, as pure functions:

- **Postgres DDL** (`create_tables`): one table per standalone record type, one per table field, with primary keys, `NOT NULL`, `UNIQUE`, `CHECK`, foreign keys and the row-level security that keeps each tenant to its own rows;
- **the migration between two versions of a schema** (`alter_tables`): the `CREATE`, `ALTER` and `DROP TABLE` statements that turn the tables of the old definitions into those of the new ones, on a database that already holds rows;
- **a REST route description** (`routes`): `/api/v1/<plural>`, one record by name at `/api/v1/<plural>/{name}` and by id at `/api/v1/<plural>/by-id/{id}`, with method, operation and success status, plus the link fields to resolve between name and id, for `erpcraft-server` (Axum) to mount later; the server resolves `{name}` to the record's id within the tenant. A single record type has only `GET` and `PUT` on `/api/v1/<name>`;
- **list and form view descriptions** (`list_view`, `form_view`): columns, sections and fields, serialisable to JSON for the generic GPUI screens.

It also holds **numbering series** (`naming`): the pattern a record type named by a series gives, checked by `Schema::new`, and the names written with it. They live here rather than in `erpcraft-core` because the schema check needs them and `erpcraft-core` depends on this crate, not the reverse; `erpcraft-core` re-exports the module as `erpcraft_core::naming`.

Change the definition, never the generated output (`.claude/skills/erpcraft-schema-changes`).

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/definition.rs` | `RecordType`, `Section`, `Field`, `FieldKind`, `NamingRule`, `RecordKind` and their builders; serde so definitions can live in files |
| `src/schema.rs` | `Schema::new`: every check on a set of definitions; the generators accept only a `Schema` |
| `src/ident.rs` | `SqlIdent`, the only way a name reaches SQL, and string-literal quoting |
| `src/error.rs` | `MetaError`, one variant per refusal |
| `src/ddl.rs` | `create_tables`: Postgres DDL, each table followed by its row-level security; `TENANTS_TABLE`, `CURRENT_TENANT_FUNCTION` and `ISOLATION_POLICY`, the names it takes from `erpcraft-db` |
| `src/routes.rs` | `routes`: the REST route description |
| `src/views.rs` | `list_view`, `form_view`: the UI descriptions |
| `src/alter/mod.rs` | The migration between two schemas: declares the files below and re-exports `alter_tables` and its options |
| `src/alter/plan.rs` | `alter_tables`: compares the two schemas table by table and puts the statements in their fixed order |
| `src/alter/tables.rs` | The tables a schema stands for (its own and child tables), and `CREATE TABLE` for a new one through `create_tables`'s builder |
| `src/alter/columns.rs` | The changes to a table both schemas have, field by field: columns added, widened, narrowed, made required or optional, dropped; unique keys, checks and defaults |
| `src/alter/field_sql.rs` | One field's column line, unique key, check and foreign key, taken from `create_tables`'s own code |
| `src/alter/names.rs` | The names Postgres gives the unique keys and checks `create_tables` leaves unnamed, so a migration can drop them |
| `src/alter/options.rs` | `AlterOptions`: values for columns that become `NOT NULL` (`Fill`, `FillValue`, `Literal`) and the lossy changes allowed (`DataLoss`) |
| `src/permissions/mod.rs` | Permission rules as data on the record type: declares the files below and re-exports them |
| `src/permissions/kind.rs` | `PermissionType`: read, write, create, delete, submit, cancel, amend, report, export (ported from Frappe's DocPerm, MIT) |
| `src/permissions/set.rs` | `PermissionSet`: a set of permission types, one bit each, read and written as a list of names |
| `src/permissions/rule.rs` | `PermissionRule` (role, permissions, `if_owner`) and `DefaultPermission` (ported from Frappe's DocPerm, MIT) |
| `src/permissions/check.rs` | The checks `Schema::new` runs on each record type's rules, and `permission_rule_problem` (ported from Frappe's `validate_permissions`, MIT) |
| `src/permissions/defaults.rs` | `default_permissions`, `default_roles`: what the platform seeds for every tenant |
| `src/permissions/columns.rs` | `Schema::table_ident`, `Schema::link_columns`: the checked identifiers permission SQL is built from |
| `src/record_idents.rs` | `Schema::column_ident`, `Schema::child_table_ident`: the checked identifiers `erpcraft-records` reads and writes any record type with |
| `src/single.rs` | The checks only single record types need: no link to a single, no table or unique field on one, no plural |
| `src/naming/mod.rs` | Numbering series: declares the files below and re-exports the pattern, the context, the errors and the counter's limits |
| `src/naming/pattern.rs` | `SeriesPattern::parse`: a pattern as typed parts (`Part`, `DateToken`), and `check_name_length`; GPL-3.0-only, ported from Frappe's `naming.py` (MIT) and ERPNext's naming variables |
| `src/naming/format.rs` | `SeriesPattern::prefix`, `format` and `parse_name`, with `SeriesContext`, `SeriesName`, `ParsedName`; GPL-3.0-only, ported like `pattern.rs` |
| `src/naming/date.rs` | `SeriesDate` and the date tokens' values: day of the year, ISO weekday, Frappe's consecutive week (ported from `naming.py`, MIT) |
| `src/naming/counter.rs` | `MAX_COUNTER`, `next_counter`, and the number's digits written into and read from a fixed buffer |
| `src/naming/check.rs` | `check_series`, what `Schema::new` runs on a series: the pattern parses, its field tokens name usable fields, and no name can pass 140 characters |
| `src/naming/error.rs` | `PatternError` (a pattern refused) and `NameError` (a name that could not be written or read) |
| `src/naming/proofs.rs` | The Kani proofs: the digits' round trip as a text half and an arithmetic half, the counter's bound, the step never wraps, the number found between prefix and suffix; a whole-name proof only with `--cfg erpcraft_kani_large` |
| `tests/generate.rs` | Snapshot tests of every generator on the sample record types, and a check that a rename touches no link |
| `tests/alter.rs` | Snapshot tests of `alter_tables`, one per kind of change on two versions of a tiny schema, and its refusals |
| `tests/record_types/` | The sample record types: `currency.rs` (written new) and `company.rs`, `account.rs`, `mode_of_payment.rs` (ported subsets of ERPNext DocTypes, GPL-3.0-only, sources in each header) |
| `tests/single.rs` | The DDL, routes and form of a single record type, written out by hand, and each refusal only a single has |
| `tests/record_types/settings.rs` | The sample single record type (written new), checked by `tests/single.rs` in a schema of its own so the snapshots stay as they are |
| `tests/snapshots/` | The accepted generator output, reviewed by hand against the definitions |

The snapshots are output generated from the ported definitions, so they are GPL-3.0-only like those definitions (Copyright (c) Frappe Technologies Pvt. Ltd. and contributors; modified by the ERPCraft contributors). insta's file format leaves no room for a header, so this note carries it.

## How the generated schema is shaped

- **Every table is per tenant** (`docs/plan.md`, rule 4): `tenant_id BIGINT NOT NULL` leads every key, `UNIQUE` is unique per tenant, and links are composite foreign keys on `(tenant_id, column)`, so a record cannot link into another tenant. Every standalone table's `tenant_id` references `tenants (id)` (`TENANTS_TABLE`), which `erpcraft-db` creates before any record type, so no record belongs to a tenant that does not exist.
- **Every table keeps to its tenant in Postgres too** (`docs/plan.md`, "Tenant isolation"): each generated table, standalone, single or child, and each new one in a migration from `alter_tables`, is followed by `ALTER TABLE ... ENABLE ROW LEVEL SECURITY` and the policy `tenant_isolation` (`ISOLATION_POLICY`) for every command, `USING` and `WITH CHECK` `("tenant_id" = current_tenant_id())`. `current_tenant_id()` (`CURRENT_TENANT_FUNCTION`) is the tenant the transaction acts for, which `erpcraft-db` creates (`20261227090000_tenant_isolation.sql`); with none, no row is visible or writable. Row-level security is enabled, not forced, so the tables' owner (migrations, the set-up program) is exempt. A record type added later gets the policy without anyone remembering it; the tables of migrations older than that one were given it by that migration.
- **Records are keyed by a numeric id** (`docs/plan.md`, "Records are keyed by numeric id"): `id BIGINT GENERATED ALWAYS AS IDENTITY`, `PRIMARY KEY (tenant_id, id)`. The ledger is insert-only, so anything it points at needs a key that never changes.
- **`name` stays** (`VARCHAR(140) NOT NULL`, `UNIQUE (tenant_id, name)`), set by the naming rule (a required data field, a numbering series, or the module's own code) and renamable. The API, the UI and the differential tests keep using names; the server turns them into ids at the edge. `id` is reserved like `name`, so no field may use it.
- **Single record types** (`RecordKind::Single`, Frappe's `issingle`) hold exactly one record per tenant, such as a tenant's settings. Their table has no `id` and no `name`: `tenant_id` alone is the primary key (and references `tenants (id)`), and their fields become columns as for a standalone type, links included. Nothing can link to a single and it has no table fields (child rows are keyed by their parent's id), no unique fields and no plural; it has a form view but no list view, and only `GET` and `PUT` routes. Making the one row for each tenant, with defaults for the required fields, is the migration's job, as the engine has no column defaults yet.
- **Child rows** live in `<parent>__<field>`, keyed by `(tenant_id, parent, idx)` where `parent` is the parent's id (`BIGINT`), deleted with their parent (`ON DELETE CASCADE`). `__` is refused in defined names, so a generated name never collides.
- **Links** store the target's id (`BIGINT`) and reference `(tenant_id, id)`, with no `ON UPDATE CASCADE` anywhere: a rename changes one row and leaves every link intact. On delete they keep the default `NO ACTION` (a linked record cannot be deleted). All tables are created before any link is added, so cycles and self-links work in any order.
- **Money** (`Currency`) is `BIGINT` minor units of the currency in a named link field of the same record; never `NUMERIC` with a fraction, never float.

## How the ALTER generation works

Migrations are append-only, so a changed definition needs a migration from the old tables to the new ones, never a second `CREATE TABLE`. `alter_tables(old, new, options)` writes it from the two checked schemas; `erpcraft-db/tests/alter_apply.rs` applies each kind of change on Postgres and checks the catalogue then equals a fresh `create_tables` of the new schema, and `erpcraft-db/tests/schema_drift.rs` checks that all migrations together end in the tables of the current definitions.

- **Tables are compared by name.** Each schema stands for its record types' tables and their child tables (`parent__field`). A table only the new schema has is created by `create_tables`'s own builder; one only the old schema has is dropped, which needs `DataLoss::DropRecordType` (a record type and its child tables) or `DataLoss::DropField` (a removed table field) in the options. Tables that go are dropped in one `DROP TABLE` statement, without `CASCADE`, so a table that something else still references stops the migration.
- **Columns are compared by field name**, so a renamed field is a dropped field and a new one. A new column is added the way `create_tables` writes it when that is safe on a table with rows (nullable, or a check field with its default). A required field needs a `Fill` for the rows already there, or it is refused (`MetaError::MissingFill`, naming record type and field): `FillValue::Default` adds the column `NOT NULL DEFAULT value` and drops the default again, `FillValue::Backfill` adds it empty, updates every row and then sets `NOT NULL`. A field that becomes required gets its empty rows set to its fill value before `SET NOT NULL`. The value is checked against the field (type, length, select options, no control characters) and quoted like every other literal.
- **What changes in place:** a longer data field (`ALTER COLUMN ... TYPE`), a unique key added or dropped, a select field's options (its check dropped and added again), a check field's default, a field made optional. A new link column gets its foreign key at the end, once every table exists, as in `create_tables`.
- **What loses data** is refused (`MetaError::LossNotAllowed`) unless the options carry the matching `DataLoss`: dropping a field or a record type, shortening a data field (values are cut with `left`), and changing a field's type, a link's target or a money field's currency field (the old column is dropped and the new one added).
- **What no migration expresses** is refused (`MetaError::UnsupportedChange`): a record type's kind or naming rule changing, or a new table of a record kind this module cannot create. An option the migration does not use is refused too (`UnusedFill`, `UnusedAllow`), so a mistyped field name cannot pass unnoticed. Labels, plurals, sections and list or read-only flags have no SQL and give none.
- **Constraint names** are the ones Postgres gives the unnamed constraints of `create_tables`: added constraints stay unnamed (so Postgres names them the same way), and dropped ones are named by Postgres's rule (`<table>_tenant_id_<column>_key`, `<table>_<column>_check`, the longer part shortened first past 63 bytes), worked out in `src/alter/names.rs`.
- **Order is fixed:** column and constraint drops, then dropped tables, new tables, column changes, and foreign keys last; within each, the order of the record types and fields in the new schema (the old one for drops). Every name goes through `SqlIdent`.
- **Column order is not kept:** Postgres appends a new column and cannot move one, so the catalogue comparisons leave column positions out.

## Numbering series

A record type named by a series (`NamingRule::Series`) gives a pattern as ERPNext writes it, `SINV-.YYYY.-.#####`: parts separated by `.`, with one run of `#` for the number. `Schema::new` parses it (`naming::SeriesPattern::parse`) and refuses a bad one with `MetaError::InvalidSeries` and a `PatternError` saying why.

- **Parts:** literal text (`A-Z`, `0-9`, `-`), date tokens `YYYY`, `YY`, `MM`, `DD`, `JJJ` (day of the year) and `WW` (Frappe's consecutive week: ISO 8601, but 0 for early January days ISO gives the previous year and 53 for late December days it gives the next), `ABBR` (the company abbreviation, at most `MAX_ABBR_LENGTH`, 10, characters; Company's `abbr` field is defined with the same number, `ABBR_FIELD_LENGTH`, so every company's abbreviation fits), and `{field}` (a data, select, int or date field of the record type). Empty parts are skipped, as in Frappe.
- **Refused:** an empty or over-long pattern, no `#` run or two, a run longer than 19 (the counter's digits), a `#` inside other text, a malformed field token, a field that is missing or cannot go into a name (a link, text, money, check or table), `FY`, `TFY` and `timestamp` (not supported yet), and a pattern whose longest name could pass the 140-character name column (fields at their maximum length, the abbreviation at 10, the number at its `#` count). Unlike Frappe, a pattern without `#` is refused rather than given `.#####`, and a field token needs braces.
- **Writing and reading:** the prefix is everything before the number, filled in from a `SeriesContext` (the date, which the caller chooses, the abbreviation, field values as text); the counter is kept per tenant, pattern and prefix, so a year in the prefix starts the count again. The number is padded to the `#` count and written in full when wider; a name that would pass 140 characters is refused (`NameError::NameTooLong`). `parse_name` takes the same context, so the text around the number must match exactly and only a number as the pattern writes it is read (no extra leading zeros).
- **The counter** is a `u64` up to `MAX_COUNTER` (`i64::MAX`, the database's `BIGINT`); `next_counter` refuses to step past it rather than wrap, as Postgres refuses `current + 1` there.
- **Gap-free:** the database hands out the numbers, in the transaction that inserts the record, under a row lock on the counter (`erpcraft-db`, `migrations/20261213090000_numbering_series.sql`), so a rolled-back transaction gives its number back. Concurrent posters to one series and prefix wait for each other; that cost is accepted (`docs/plan.md`, "The database as the last line").
- **Proofs** (`src/naming/proofs.rs`, `cargo kani -p erpcraft-meta`): writing a number and reading it back is proven in two halves, as for money, because the solver does not finish them together. The text half: any digits a counter can have, written at any `#` count and scanned, come back the same. The arithmetic half: every counter value's digits are such digits, and one digit taken off is put back exactly with checked operations. The induction over the digits that joins them is by hand, and the unit test `writing_then_reading_round_trips_around_every_power_of_ten` runs the whole trip. Also proven: reading any 20 bytes never gives more than `MAX_COUNTER`, the step never wraps, and the number is found exactly between any prefix and suffix. The proof through `format` and `parse_name` themselves is too slow for CI and compiled only with `--cfg erpcraft_kani_large`. Date, abbreviation and field tokens are covered by unit tests only.

## Safety

- Every name that reaches SQL or a URL is 1–63 characters of `a-z`, `0-9` and `_`, starts with a letter, and is double-quoted anyway. Select options are checked for control characters and emitted as literals with `'` doubled.
- Non-test code never panics; every refusal is a `MetaError` naming the record type and field.

## Permission rules

A record type lists its default permission rules (`RecordType::permission`): for a role, the operations it may do (`PermissionType`, Frappe's DocPerm rights that act on records) and Frappe's `if_owner` flag. `Schema::new` checks them as Frappe's `validate_permissions` does (one rule per role and owner flag, at least one basic right, cancel needs submit, submit, cancel and amend need write, submit and amend only on a `submittable` record type) and adds two checks of its own (write needs read, no rules on a child record type). `default_permissions` lists every rule for the platform to seed per tenant; the generators' other output does not change. Frappe's permission levels (`permlevel`) and the rights `select`, `print`, `email`, `share`, `import` and `mask` are left out.

`SqlIdent` is public so the permission SQL in `erpcraft-permissions` can quote the table and link columns `Schema::table_ident` and `Schema::link_columns` hand out; only this crate can make one.

## Audit markers

A field may be marked `sensitive` (a secret: the audit log never names it) or `personal` (personal data: the audit log records that it changed, never its value), for `erpcraft-core`'s `audit` module (#62). Both default to false when a definition leaves them out, and no generator reads them, so marking a field changes no table, route, view or snapshot.

## Not yet

Indexes on link columns, renaming a field or record type in place (a rename is a drop and an add), `Float`/quantity and other field types, the fiscal-year series tokens (`FY`, `TFY`), permissions, importing ERPNext DocType JSON directly, and a running server.
