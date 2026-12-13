# erpcraft-records

Create, read, replace, update, delete and list for any record type of a checked `erpcraft_meta::Schema`, over Postgres, built from the definitions alone (#13). A library the HTTP server calls for every record route; it has no routes of its own. The wire shapes (`Record`, the field details of a refused body, the largest page) are `erpcraft-api`'s.

## How it works

- **On the caller's transaction.** `Records::new(Arc<Schema>)` holds the schema; every method takes the caller's `&mut PgConnection` and a `Scope` (the principal and the record type) and never begins, commits or rolls back. The write, its audit row and whatever else the caller writes (the server's idempotency row) commit or roll back together. After an error the caller rolls back; `RecordError::is_serialization_failure` says when the transaction may run again (`40001`, `40P01`).
- **Guarded before data.** Every operation asks `erpcraft_permissions` first: `authorize` with `Subject::Stored` for a read, replace, update or delete, with `Subject::RecordType` before a create looks up any link name and then `Subject::New` with the body's link values, and once more with the values a change will leave, so a record cannot be moved where the user may not write. A list adds `list_filter`'s condition to its `WHERE`. A refusal is `RecordError::Refused`, a record the tenant lacks `RecordError::NotFound`; a link to a record the user permissions refuse is not a refusal but `Invalid`, exactly as a link naming no record (below). Every statement names the tenant.
- **Names at the edge, ids inside.** A `Key::Name` is turned into the id once. A link in a body carries the target's name, looked up in the caller's tenant (each name once per request) and stored as the id; a name with no record is refused as `Invalid`, naming the field (`lines[1].company` in a row). A link to a record the caller's user permissions refuse is refused the same way, the same field and the same words (``names no `company` record``), so a caller can tell neither from the other: the second check (`store/link_guard.rs`) asks the decision again with each refused link emptied, at most once per link field, and names every refused or missing link at once. What the decision reads is loaded once (`erpcraft_permissions::load_policy`) and each round is decided in memory, so the same three queries run whichever links are refused or missing, and neither their number nor their time says which linked records exist. A refusal that does not depend on links (no rule, owner-only rules, a user restricted to some records of the record type) stays `Refused`, even when a link names no record. All of it happens before a series number is taken and before anything is written. Reads give the name back through a subquery.
- **What a record looks like.** `id`, `name`, then every field, `null` when empty; a table field is an array of row objects in `idx` order; money is the stored integer of minor units as a decimal string (`"12050"`), never a JSON number; dates are `YYYY-MM-DD`. A single record type's record has no `id` and no `name`.
- **Bodies are checked before the database.** Unknown fields, read-only fields and wrong types are refused, as are a missing required field, a select value outside its options, a data value longer than its field or holding control characters, and more than 1000 rows in a table field. `id` and `name` may be sent back unchanged but never set: the database gives the id and the naming rule the name. Every problem is reported at once, one `ErrorDetail` per field.
- **Replace and update.** Replace takes the whole record: absent optional fields become empty and absent table fields lose their rows. Update lays the request's keys over the stored record and then checks the result as a replace; a table field in it replaces all its rows, and the rows it keeps lose their read-only fields (a read-only field the request sends is still refused). Both lock the row (`FOR NO KEY UPDATE`), read it as it was, then write only the columns that changed and the table fields whose rows differ in their writable fields, and move `modified_at` on (below). A change of the rows alone updates the record's own row too; a change of nothing writes nothing.
- **Versions.** A record's version is its row's `modified_at` as microseconds since the epoch, bound to the record: given as `erpcraft_api::RecordVersion` in `Stored::version`, its token is `<id>.<micros>` for a standalone record and `<micros>` for a single record type's (both decimal; clients treat it as opaque), by every read, create, replace and update, read in the statement that reads the row (a write's, after the write, in the caller's transaction). Every update sets `modified_at` to the later of `now()` and the old value plus one microsecond, under the row lock it holds, so the version strictly increases on every stored change, two changes in one transaction included (whose `now()` stands still), and never repeats; no column was added for it. Replace, update and delete take a `WriteTarget` (`Key::expecting(Some(&version))`; a plain `Key` converts into one that expects nothing): with a version, replace and update compare it under the row's lock and delete compares it after reading the row and again in its own `DELETE ... WHERE`, so a change committed in between cannot slip through. A different version is `RecordError::PreconditionFailed`, with nothing changed; so is a token with another record's id or one not in the form the record type uses, which cannot be this record's version (not a bad request). The id is in the token because a name does not identify a record over time: a record renamed away and another created under its old name in one transaction share that transaction's `now()`, and a version of microseconds alone, stated on a write by name, would pass for the other record. The version covers the record's own row and its child rows, not the names of the records its link fields show: a linked record's rename changes the body a read gives without changing the version, and a saved body's link name is resolved again when it is written back (issue #77). `Records::read` reads the row (with the version) and the child rows in separate statements: under `READ COMMITTED` a change of child rows alone can commit in between, so the version can be older than the children returned (a needless `PreconditionFailed` later, never a lost update); a caller that needs them to match reads at `REPEATABLE READ` or above, as the server's `GET` does. It is checked after the permission checks (a record the caller may not write is `Refused` as before, which the server answers as missing when they may not read it) and before the body is checked. erpcraft-auth's disable moves a user's `modified_at` by the same rule. A read-only table field is never rewritten: its rows stay as stored. Writing only what changed matters: the application role may update only some columns of some tables (a currency's names, symbol and flag).
- **The database's refusals are mapped.** A unique key taken is `Conflict` naming the field; a delete refused by a foreign key (other records link to it) is `Conflict`; a check constraint tied to a field is `Invalid` naming it; other checks (a trigger refusing a time zone) are `Invalid` with no details. Each comes as `RecordError::RefusedByDatabase`, which keeps the database error (SQLSTATE, table, constraint) as its source for the log; `RecordError::for_client` gives the `Conflict` or `Invalid` inside.
- **Audited.** Every create, change and delete writes its `erpcraft_audit` row (`Actor::User`) on the same connection, from the record as read back after the write. A single record type's record is keyed by its tenant alone, so its rows carry the tenant's id as `record_id`.
- **Lists.** Keyset pages in id order: one row more than the limit is fetched to know whether more follow, and the cursor is opaque (today `i` and the last id). A limit of 0 or above `MAX_LIMIT` is `InvalidLimit`, a cursor this crate did not make `BadCursor`.
- **Numbering series.** A record type named by a series (`NamingRule::Series`) is created like any other, and its name comes from the series in the create's own transaction. Before the second permission check the pattern is filled in: `{field}` tokens from the checked body (a data or select value as it stands, an int in decimal, a date as `YYYY-MM-DD`), `ABBR` from the abbreviation of the company the record's `company` link names, and date tokens from today in the tenant's time zone (Tenant Settings' `time_zone`), read from the database (`now()` is the transaction's start), never from the server's clock; only the values the pattern uses are read. A value missing is `Invalid` naming its field (`company` for `ABBR`). Once the permission is granted, `numbering_series_next` (`erpcraft-db`) takes the next number on the same connection, immediately before the insert, so a refused create takes no number and a rolled-back one gives it back. A body may not carry `name`. A counter past its largest or a name too long for the name column is `Conflict`. Two creates on one prefix wait for each other at `READ COMMITTED`; at `SERIALIZABLE` the second fails with `40001` and the caller retries.
- **Server defaults.** A Company without an abbreviation gets the initials of its name, as ERPNext does (`erpcraft_core::default_company_abbr`); a given one is trimmed.
- **Safe SQL.** Identifiers come only from the checked schema (`erpcraft_meta::SqlIdent`, through `Schema::table_ident`, `column_ident` and `child_table_ident`); every value is a bound parameter.

## Not allowed here

Some platform record types are written by their own crates, or the database does not let the application role make or remove them; the generic operations refuse those with `RecordError::NotAllowedHere` rather than fail half way:

| Record type | Refused | Why |
|---|---|---|
| Currency | create, delete | ISO 4217's list: the application role may not insert or delete, and `code` stays fixed (`numeric_code` and `minor_units` too) |
| Country | create, delete | ISO 3166-1's list, as for currencies; `code` stays fixed |
| User | create, replace, update | `erpcraft-auth` normalizes the email, keeps the name equal to it and revokes sessions when a user is disabled |
| Attachment | create, replace, update, delete | `erpcraft-files` writes the stored file with its row, asks for Write on the record it is attached to before a delete, and sweeps the stored content after; the role has no `UPDATE` on the table |
| Every single record type | create, delete, list | one record per tenant, made with the tenant |
| A Series naming rule with `ABBR` | create | only when the record type has no `company` link to Company to take the abbreviation from |
| A Custom naming rule | create | only User Permission and Permission Rule, named by a random UUID as Frappe names them by a random hash |

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/records.rs` | `Records`: the public operations, each delegating to `ops`, and `load_without_permission_check` (a stored record by id with no permission check, for a caller that has authorized the operation itself, never for a request's own read) |
| `src/scope.rs` | `Scope`, `Key`, `WriteTarget`, `Stored`, `PageRequest`, `Page` |
| `src/version.rs` | A record's version: `Stamp` (the record's id, `None` for a single record type, and `modified_at` in microseconds, as read), its SQL expression, the `RecordVersion` it is given as (`<id>.<micros>` or `<micros>`), and the comparison with an expected one |
| `src/error.rs` | `RecordError`, its conversions, `for_client` and `is_serialization_failure` |
| `src/shape.rs` | `Shape`: a record type's table, columns and child tables, from the schema |
| `src/policy.rs` | Which operations, keys and naming rules the generic path honours, per record type |
| `src/defaults.rs` | Server defaults applied to a body before it is checked (Company's abbreviation); GPL-3.0-only, adapted from ERPNext's `validate_abbr` |
| `src/cursor.rs` | The opaque list cursor |
| `src/body/mod.rs` | Re-exports of the body checks |
| `src/body/check.rs` | `check_body`: a whole body against its shape, rows included |
| `src/body/value.rs` | `Checked` and `check_value`: one field's value against its kind |
| `src/body/date.rs` | `is_iso_date` |
| `src/body/identity.rs` | `id` and `name` in a body, the name the naming rule gives, merging an update |
| `src/body/series.rs` | What a numbering series takes from a checked body: which database values its tokens need, and the text of its `{field}` tokens |
| `src/sql/mod.rs` | Re-exports of the statement builders |
| `src/sql/select.rs` | The statements that read records, rows, names and locks |
| `src/sql/write.rs` | The statements that insert, update and delete records and rows |
| `src/sql/bind.rs` | `SqlValue` and binding values in order |
| `src/sql/decode.rs` | Reading a row into a record |
| `src/store/mod.rs` | Re-exports of the work done on the connection |
| `src/store/load.rs` | Finding, locking and loading records with their rows |
| `src/store/links.rs` | `resolve`: link names into ids |
| `src/store/write.rs` | Executing inserts, updates, row rewrites and deletes |
| `src/store/series.rs` | A numbering series' name: its tokens filled from the body, the company and today in the tenant's time zone, and the next number taken just before the insert |
| `src/store/db_error.rs` | The database's refusals as `RecordError`s |
| `src/store/guard.rs` | The permission check and the audit row |
| `src/store/link_guard.rs` | A write's second check: links naming no record and links the user permissions refuse, refused alike as `Invalid` |
| `src/ops/mod.rs` | Re-exports of the operations |
| `src/ops/create.rs` | Create |
| `src/ops/read.rs` | Read |
| `src/ops/change.rs` | Replace and update |
| `src/ops/delete.rs` | Delete |
| `src/ops/list.rs` | List |
| `src/ops/support.rs` | What the operations share |
| `tests/records.rs` | Postgres tests on the platform's Company, Currency and Tenant Settings |
| `tests/child_rows.rs` | Postgres tests on a made-up record type with money, dates and child rows; a change of rows alone moves the record's version on |
| `tests/versions.rs` | Postgres tests on versions: the record's id and `modified_at` in microseconds, a version of a record renamed away refused on the record that took its name in the same transaction, one microsecond more per change within a transaction (a create, an update, a rename), no change for a write of nothing, a stale version refused with nothing changed (before the body is checked), a delete with the current version, the single Tenant Settings record, and a refusal by permission coming before the version |
| `tests/series_names.rs` | Postgres tests on made-up record types named by numbering series: consecutive names, refused and rolled-back creates, date, `ABBR` and field tokens |
| `tests/support/mod.rs` | Helpers the Postgres tests share |

The Postgres tests are built only with `--features postgres-tests` and need `ERPCRAFT_TEST_DATABASE_URL`, as `erpcraft-db`'s do; they include its `tests/common` helpers by path.

## Decisions

- Money crosses as a decimal string of the stored integer of minor units: JSON numbers lose precision past 2^53 and floating point is never used for money. Dates cross as text cast in the statement (`$n::date`, `to_char`), because sqlx is built without `chrono` and `time` here.
- The update path checks the merged record as a whole, so an update can never leave a record a replace would refuse.
- Delete does not lock the row first: `FOR NO KEY UPDATE` needs the `UPDATE` privilege, which not every table grants the application role (attachments, which the generic path no longer deletes, grant none). A change committed between the read and the delete leaves the audit row's "before" one change old unless the caller runs at `REPEATABLE READ` or above. With an expected version, the delete statement itself compares the version, so such a change makes it `PreconditionFailed` instead.
- A version is `modified_at`, not a counter column: every record table already had it, so nothing was migrated. The rule that keeps it strictly increasing lives in the update statement, so a row written by SQL outside this crate (a migration, an administrator) moves it only if that SQL does the same; erpcraft-auth's disable does.
- A single record type's record is checked against its link values (`Subject::New`), since `erpcraft_permissions` loads stored records by id and a single has none. Tenant Settings has default rules (System Manager read and write, All read), as any other record type's.
- The record type is checked before any link name in a body is looked up, so a caller without the right gets `Refused` and never learns whether a name exists. Create asks `authorize` with `Subject::RecordType` first; `erpcraft-core` answers a change asked about the type alone with `RecordNeeded` once a rule grants it, which counts as granted here, and every other refusal stops the call. Replace and update already ask about the stored record (role rights first) before they resolve links. The later check on the record's facts, with the resolved links, is what applies the user permissions.

## Not yet

- Record types named in code (`NamingRule::Custom`) other than by a random UUID.
- A series date taken from a field of the record (a posting date) instead of today: ERPNext fills date tokens from today unless the pattern names a field, and `{field}` tokens already take a date field's value as text.
- Owner-only permission rules: records have no owner column yet.
- Submit, cancel and amend.
- Filters, sorting and field selection on lists.
