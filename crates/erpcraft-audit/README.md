# erpcraft-audit

ERPCraft's audit log over Postgres (#62): who changed which record, when, and what it was before. A library the API server (#65) calls on every create, change, delete, submit and cancel; it has no routes. What changed is worked out by `erpcraft-core`'s `audit` module (a port of Frappe's `get_diff`, pure); this crate writes the rows and reads them back. The table is `erpcraft-db`'s `migrations/20261215090000_audit_log.sql`, and the Postgres tests are in `erpcraft-db`'s `tests/audit_log.rs`.

## How it works

- **`record(conn, schema, &Entry)`** writes one row on the caller's connection. Called inside the transaction that makes the change, the row commits or rolls back with it, so a change is never kept without its row nor a row without its change. The `Entry` names the tenant, the actor (`Actor::User` or `Actor::System` with a lower snake case word from the code), the record type and id, and the `Event`: the operation with the record as it was and as it is. The diff, the record name the row may keep and the JSON are made here, never by the caller. A change that changes nothing writes no row and returns `None`; every other operation writes one.
- **`history(conn, schema, &HistoryRequest)`** reads a record's rows, newest first, a page at a time (`Page { before, limit }`: 20 rows by default, at most 100, the next page starting before the last row's id). It first asks `erpcraft_permissions::authorize` whether the principal may read the record, the same check that guards the record itself, and then reads only that tenant's rows of that record.
- **`single_history(conn, schema, &HistoryRequest)`** reads the rows of a single record type's one record (Tenant Settings), whose rows carry the tenant's id as the record id: `request.record_id` must be the tenant's id. Its table has no `id` column for `history`'s check to load the record by, so read is decided on the record's link values, loaded by the tenant (`Subject::New`), the check `erpcraft-records` makes before reading the record.
- **Link values the reader may not see are hidden.** Both reads decide on the record as it is now, so a row could show a link value the record held once (a company, a currency) that the reader's user permissions refuse today. Each page goes through `hide`: every old and new value of a link field of the record itself is checked by the rule a read applies to a record's links (`erpcraft_permissions::link_restrictions`), and a value outside it becomes `null`, its field named once in the row's `hidden` (empty when nothing is). Rows are never dropped, so the page's length and cursor stay as they were. The log keeps link values as names, so each name is looked up in the target's table as it is now: one query for the reader's user permissions and one per restricted link field with a name on the page, never one per row. A name no record has any more (renamed or deleted) can't be shown to be allowed and is hidden, and so is a value that is not a name; an empty value never is. Child rows' links are left as stored, as reading the record leaves them unchecked.
- **A name can pass to another record, and what is promised then.** Records are named by a field (a company by its name), and changing that field renames the record, so the record a row's link meant may be gone or renamed and another record have the name now. Every record table has `created_at` (the creating transaction's start, as a row's `recorded_at` is its own's), fetched with the names in the same query: a name whose record now was created after the row was recorded can't be the record the row meant and is hidden; one created in the row's own transaction (the same time) is shown. Not promised: a record that existed before the row and was renamed onto the name later, or one created by a transaction that began before the row's and committed after it, passes that test, and the name is shown if the reader may read that record now; the reader then learns only the name of a record they may read. `created_at` comes from the database's default; nothing in the application writes it, though the application role is not refused it.
- **One snapshot for the check and the hiding.** `history` and `single_history` must run in a transaction at `REPEATABLE READ` or stricter, as the server's read-only transaction is: then the read check and the hiding see the same user permissions and the same names. At `READ COMMITTED` each statement sees its own moment, and a permission removed or a record renamed between them could be seen by one and not the other. They take a connection, not a `sqlx::Transaction`, because the erpcraft-db tests call them on bare connections; the requirement is documented, not enforced by the type.
- **The table is insert-only**: a statement trigger refuses `UPDATE`, `DELETE` and `TRUNCATE` for everyone (`23001`), and the application role is granted `SELECT` and `INSERT` only, without the id and the time, which the database sets (`now()`, in UTC).
- **Sensitive fields** (marked `sensitive` in their record type's definition: secrets) never reach the table, not even their names, so a change to a secret alone writes no row. Today no record-type field is a secret: passwords, tokens and API keys live in erpcraft-auth's own tables, which are not record types and are not audited through this crate.

## Personal data and lawful erasure

The plan's rule for personal data (`docs/plan.md`, "GDPR, CCPA": export, correction and deletion on request, never in logs) is kept by never storing a personal value in the audit log, so erasing a person never means editing history.

- A field marked `personal` in its record type's definition is stored only as "changed" (`{"kind": "personal", "field": "email"}`), never with its old or new value; so are all the fields of a table field marked personal. A record named by a personal field (a user, named by their email) is stored with no `record_name`. The actor is a bare user id. The User's `email` and `full_name` are marked personal today.
- A lawful erasure is carried out on the person's own record, by deleting it or by overwriting its personal fields through the ordinary path, which writes its own row: a `delete` or a `change` naming the fields and none of their values. The rows already written stay exactly as they were: each still says truly that this user changed that field of that record at that time, and once the record is erased the ids they keep lead to nobody. Nothing ever needs the right to update or delete audit rows, so the table stays insert-only for the application.
- Why markers rather than keyed digests of the values: a digest of a short value such as an email or a phone number can be recovered by whoever holds the key, by trying values, and it remains personal data (pseudonymised data, GDPR recital 26), so erasing it would mean a key per person to destroy and manage. A marker keeps who, when, which record and which field; the current value lives in the record for as long as it may lawfully exist.
- What this relies on: every field that holds personal data is marked `personal`, free text included, and a record type that names its records in its own code does not put personal data in the name. A value written by mistake before its field was marked can be removed only by the table's owner, outside the application, in a reviewed migration.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/error.rs` | `AuditLogError` |
| `src/write.rs` | `record`, `Entry`, `Actor`, `AuditId`: one row per operation, on the caller's transaction |
| `src/read.rs` | `history`, `HistoryRequest`, `Page`, `HistoryEntry`, `StoredActor`: a record's rows, permission-checked and paged |
| `src/hide.rs` | Hides in a page of rows the link values the reader's user permissions refuse, naming the fields in `hidden` |
| `src/single.rs` | `single_history`: a single record type's rows, keyed by the tenant, with read decided on the record's link values |

## Decisions

- The table is written by hand, not generated from a record type: it is insert-only, its time and id are the database's, its actor may be the system, its changes are `jsonb`, and it has no routes or rules of its own (the migration's header has the details).
- Changes cross into SQL as JSON text cast to `jsonb`, and the time comes back as microseconds since the epoch (`erpcraft_auth::clock::Timestamp`), because sqlx is built without its `json`, `chrono` and `time` features in this workspace.
- Child rows are matched by position, because ERPCraft's child rows are keyed by `(parent, idx)` and have no name of their own: removing a row in the middle shows the rows after it as changed.
- The user id has no foreign key: the history must outlive a deleted user, and a cascade would be refused by the insert-only trigger anyway.

## Not yet

- Records have no owner column, and owner-only permission rules stay refused (`OwnerUnknown`); both are a follow-up.
- No HTTP: the server (#65) mounts the history route and calls `record` in its write path.
- The history of a deleted record is not readable through `history` (the permission check needs the record); reading it needs a permission of its own, as Frappe gives the System Manager read on Version.
- "What did this user do" has its index but no reader yet; nor do exports of a person's data, retention (deleting rows past their keeping period, ISO 15489) or a hash chain over the rows like the one planned for the ledger.
- Frappe also records the impersonating user and the import a change came from; ERPCraft has neither yet.
