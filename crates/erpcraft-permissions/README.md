# erpcraft-permissions

ERPCraft's permission checks over Postgres (#61): a library the API server (#65) calls on every request; it has no routes. The decision itself is pure and lives in `erpcraft-core`'s `permissions` module (a port of Frappe's `has_permission`); this crate loads what it reads and writes the list filter as SQL. The tables, the seeding and the grants are in `erpcraft-db`'s `migrations/20261214100000_roles_and_permissions.sql`, and the Postgres tests in `erpcraft-db`'s `tests/roles_permissions.rs`.

## How it works

- **`authorize(conn, schema, &Request)`** answers whether a user (a `erpcraft_auth::Principal`) may do an operation (`erpcraft_meta::PermissionType`) to a record type, a stored record (by id or by name, `RecordKey`) or a record being created (`Subject::New` with the body's link values). It runs three queries (the user's enabled flag and roles, their user permissions, the tenant's rules for the record type) and one more for a stored record (its id and link values), then asks `Access::decide`.
- **`list_filter(conn, schema, (principal, record_type, first_param))`** gives a `ListFilter`: a condition such as `("tenant_id" = $1 AND ("company" IS NULL OR "company" = ANY($2)))` and its bind values, which the list query puts after `WHERE` and binds with `ListFilter::bind_to` after its own earlier parameters. It refuses a user who may not read the record type at all, and lists no row (`FALSE`) when only owner rules grant read, because records have no owner yet (#62).
- **`load_policy(conn, schema, (principal, record_type))`** makes the three queries `authorize` makes before it looks at a record and gives a `Policy`; `Policy::decide(operation, &facts)` then answers in memory, as `authorize` would with those facts. `Policy::allows_row_link(target, id)` answers, in memory too, whether the user permissions let a child row of the record link to a record (`erpcraft_core::permissions::row_link_allowed`), since the decision reads the record's own links only. `erpcraft-records` asks both several times for one write (each refused link emptied in turn, then each row's link) with the same three queries whatever the links hold. `authorize` itself goes through it.
- **`load_stored_facts(conn, schema, (tenant, record_type, &ids))`** loads the facts of many stored records of one record type (their ids and link values) in one query, keyed by id; a record the tenant lacks is left out, as `authorize` answers it `NotFound`. With a `Policy` of the same record type, `Policy::decide` then answers for each record exactly as `authorize` would by id. `erpcraft-audit` decides the rows of a user's activity this way, one policy and one query per record type, however many records a page names.
- **`link_restrictions(conn, schema, (principal, record_type))`** gives the record type's link fields the user's user permissions restrict, each with the ids it may hold (`erpcraft_core::permissions::link_restrictions`, the rule `authorize` applies to a record's links), in one query. `erpcraft-audit` hides the old link values of a history row that fall outside them; it asks `authorize` for the record first, since this says nothing about roles or rules.
- **`record_type_rights(conn, schema, principal)`** gives what the user's roles grant on every standalone and single record type (`erpcraft_core::permissions::TypeRights`: the granted rights and those only owner rules grant), child record types left out, in three queries whatever the number of record types (the user's roles, their user permissions, and the tenant's rules for every record type at once); `Policy::rights()` gives the same for one record type. The server's `GET /api/v1/meta/record-types` lists the record types with any right, and the description of one shows its rights, so the UI can hide what the user may not do. They are not decisions: every right is still decided record by record.
- **Identifiers** (tables and link columns) come only from the checked schema, as `erpcraft_meta::SqlIdent`; tenants, ids, names and record type names are binds.
- **Refusals**: `PermissionError::Refused` carries the `Refusal` for the log. The server should answer it and `PermissionError::NotFound` alike, so nobody can learn which names another company's records have.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/error.rs` | `PermissionError` |
| `src/guard.rs` | `authorize`, `list_filter`, `load_policy` and `Policy`, `load_stored_facts` (many stored records' facts in one query, for `Policy::decide`) (what `authorize` loads, once, decided in memory for any facts; `Policy::allows_row_link`, whether a child row may link to a record; `Policy::rights`, what the roles grant on the type), `record_type_rights` (the same for every record type, in three queries), `link_restrictions` (the link fields a user's user permissions restrict, for a reader of stored link values such as a history), `Request`, `Subject`: the only ways to an answer |
| `src/filter.rs` | `ListFilter`: a row filter as a parameterized SQL condition and its binds (ported from Frappe's `db_query.py`, MIT) |
| `src/load/mod.rs` | Declares the loaders, private to the crate, and re-exports `RecordKey` |
| `src/load/actor.rs` | The user's roles and user permissions (ported from Frappe's `get_roles` and `get_user_permissions`, MIT) |
| `src/load/rules.rs` | The tenant's rules for one record type, and for every record type at once (ported from Frappe's `get_valid_perms`, MIT) |
| `src/load/record.rs` | One record's id and link values, by id or by name, or many records' by id at once; `RecordKey` |

## Decisions

- The pure decision is in `erpcraft-core` (which the plan gives the permission logic, and which has no database code and builds for wasm32); the queries are here, in a crate of their own, as `erpcraft-auth` keeps sign-in's queries out of the core.
- Every tenant has its own copy of the rules, seeded from the record types' defaults, so the queries read one table; Frappe reads DocPerm unless a DocType has Custom DocPerm.
- Rules are loaded for every role and filtered in the decision, and user permissions for every record type, because the links of a record point at other record types.
- A stored record is decided on its own links: its child rows' links are not read for a read or a list (Frappe's list filter does not read them either, and the two must agree). A write's rows are checked, link by link, through `Policy::allows_row_link` (#89).
- Not yet: caching (Frappe caches roles and user permissions per user) and owners (#62).
