# erpcraft-audit

ERPCraft's audit log over Postgres (#62): who changed which record, when, and what it was before. A library the API server (#65) calls on every create, change, delete, submit and cancel, and on every password set (security events); it has no routes. What changed is worked out by `erpcraft-core`'s `audit` module (a port of Frappe's `get_diff`, pure); this crate writes the rows and reads them back. The table is `erpcraft-db`'s `migrations/20261215090000_audit_log.sql`, and the Postgres tests are in `erpcraft-db`'s `tests/audit_log.rs`.

## How it works

- **`record(conn, schema, &Entry)`** writes one row on the caller's connection. Called inside the transaction that makes the change, the row commits or rolls back with it, so a change is never kept without its row nor a row without its change. The `Entry` names the tenant, the actor (`Actor::User` or `Actor::System` with a lower snake case word from the code), the record type and id, and the `Event`: the operation with the record as it was and as it is. The diff, the record name the row may keep and the JSON are made here, never by the caller. A change that changes nothing writes no row and returns `None`; every other operation writes one.
- **`history(conn, schema, &HistoryRequest)`** reads a record's rows, newest first, a page at a time (`Page { before, limit }`: 20 rows by default, at most 100, the next page starting before the last row's id). It first asks `erpcraft_permissions::authorize` whether the principal may read the record, the same check that guards the record itself, and then reads only that tenant's rows of that record.
- **`single_history(conn, schema, &HistoryRequest)`** reads the rows of a single record type's one record (Tenant Settings), whose rows carry the tenant's id as the record id: `request.record_id` must be the tenant's id. Its table has no `id` column for `history`'s check to load the record by, so read is decided on the record's link values, loaded by the tenant (`Subject::New`), the check `erpcraft-records` makes before reading the record.
- **`record_security_event(conn, tenant, SecurityEvent)`** writes one row in `security_events` (`erpcraft-db`'s `migrations/20261221090000_security_events.sql`) for what changes an account's security but no field of its record, so the audit log has no row for it: today a password set, `SecurityEvent::PasswordChanged { user }` (users changing their own, proving the current one) or `SecurityEvent::PasswordReset { user, by }` (someone else setting it: an administrator's reset, or the first password given at create). Called inside the transaction that sets the password, so the row commits or rolls back with it. The row holds the tenant, the user, the actor and the database's time; `SecurityEvent` has no way to carry the password, its hash or its length. The table is insert-only as the audit log is (the same trigger function, `SELECT` and `INSERT` grants without the id and the time), and its checks refuse a change made by someone else or a reset of one's own password.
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
| `src/single.rs` | `single_history`: a single record type's rows, keyed by the tenant, with read decided on the record's link values |
| `src/security.rs` | `record_security_event`, `SecurityEvent`: one row per password set, on the caller's transaction |

## Decisions

- The table is written by hand, not generated from a record type: it is insert-only, its time and id are the database's, its actor may be the system, its changes are `jsonb`, and it has no routes or rules of its own (the migration's header has the details).
- Changes cross into SQL as JSON text cast to `jsonb`, and the time comes back as microseconds since the epoch (`erpcraft_auth::clock::Timestamp`), because sqlx is built without its `json`, `chrono` and `time` features in this workspace.
- Child rows are matched by position, because ERPCraft's child rows are keyed by `(parent, idx)` and have no name of their own: removing a row in the middle shows the rows after it as changed.
- The user id has no foreign key: the history must outlive a deleted user, and a cascade would be refused by the insert-only trigger anyway.
- Security events have a table of their own rather than a new audit log operation: the log's `operation` check would have to be widened, every reader of the log (a record's history, the change feed, `erpcraft_core::audit::Operation`) would have to learn an operation that changes no field, and the change feed would tell everyone who may read a user that their password changed.

## Not yet

- Records have no owner column, and owner-only permission rules stay refused (`OwnerUnknown`); both are a follow-up.
- No HTTP: the server (#65) mounts the history route and calls `record` in its write path.
- The history of a deleted record is not readable through `history` (the permission check needs the record); reading it needs a permission of its own, as Frappe gives the System Manager read on Version.
- "What did this user do" has its index but no reader yet; nor do exports of a person's data, retention (deleting rows past their keeping period, ISO 15489) or a hash chain over the rows like the one planned for the ledger.
- Frappe also records the impersonating user and the import a change came from; ERPCraft has neither yet.
