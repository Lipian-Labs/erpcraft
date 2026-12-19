# erpcraft-files

ERPCraft's attachments (#64): files attached to records (drawings, supplier invoices, certificates, photos). A library the API server calls: `erpcraft-server`'s attachment routes (#65) are its HTTP face. The `attachment` record type is in `erpcraft-core` (ported from the Frappe framework's File, MIT), its table, triggers and grants in `erpcraft-db`'s `migrations/20261215100000_attachments.sql`, and the Postgres tests in `erpcraft-db`'s `tests/attachments.rs`.

## Deployment rule

File content never goes into Postgres; it lives in a content store. The store must be reachable by every server: a shared or network folder mounted on each, or S3-compatible object storage. Never a container's own disk: a second server must be able to take over and find every file (the deployment rule of #93). `ObjectContentStore::in_memory` is for tests only.

## How it works

- **Checks at the boundary** (`checks`), before anything is stored, each refusal its own error (`CheckError`, `NameError`) with a message safe to show the user:
  - the file name: not empty, at most 140 characters, no `/` or `\`, no control character or invisible direction-changing character, no leading dot, no leading or trailing space, no trailing dot, none of `< > : " | ? *`, and no Windows device name (`CON`, `NUL`, `COM1`, `LPT1`... with any extension). Frappe strips `/` and replaces `/ \ % ? #`; ERPCraft refuses instead, and is stricter, because the name travels to other people's computers on download (it is never a path here);
  - the size: not empty, at most `UploadLimits::max_size` (`DEFAULT_MAX_FILE_SIZE`, 25 MiB, when the deployment sets nothing). The server must refuse a larger request body before reading it;
  - the kind: an allow-list of `FileKind`s (PDF, PNG, JPEG, GIF, WebP, TIFF, Word, Excel and PowerPoint, Word and Excel 97-2003, OpenDocument text, spreadsheet and presentation, plain text, CSV, STEP and DXF), checked by the extension and then by the content: binary formats by their signature (`infer`), text formats as UTF-8 with no control characters and no binary signature, STEP by its `ISO-10303-21;` header, DXF by its first `SECTION`. A deployment may narrow the list (`UploadLimits::allowed`) but not add a kind nothing would check. Left off on purpose: SVG and HTML (scripts), archives, executables, binary CAD formats.
- **Storage keys** (`ContentKey`): `tenants/<tenant id>/sha256/<first two hex digits>/<64 hex digits>`. Never the file name. The tenant comes first, so content is never shared across tenants; within a tenant, identical files share one stored copy. The database checks every row's `storage_key` is exactly this.
- **Content stores** (`ContentStore`, a trait; `ObjectContentStore`, over `object_store`): put, get, delete and exists. Content under a key never changes, so every operation may be repeated. The local folder writes a staging file, flushes it and renames it into place (`object_store`'s `LocalFileSystem` with fsync on), so a crash leaves the old state or the whole file. S3 takes a bucket, region, endpoint, key pair, an optional key prefix, path-style or virtual-hosted addressing, and plain HTTP or unverified certificates only when asked; `Debug` never shows the keys.
- **Upload** (`AttachmentService::upload`), in this order: the checks (on a blocking thread, with the hash), then whether the user may write the record (`erpcraft-permissions`), then on the caller's transaction the advisory lock on the content, the row, and last the content, unless the tenant has it already. The row is visible only once the caller commits, after the content is stored, so a crash leaves at worst content no row names, never a row without content. A refused upload stores nothing and writes nothing.
- **Download** (`download`), **metadata** (`get`) and **list** (`list`): only when the user may read the record the file belongs to. Refused and not found stay apart (`FileError::Refused`, `FileError::NotFound`) as `erpcraft-permissions` keeps them; the server shows both as "not found". Another tenant's attachment is not found. The content is checked against the row's size and SHA-256 before it is handed out.
- **Delete** (`delete`): only when the user may write the record. It deletes the row; the content goes with the sweep.
- **Tenants**: upload, download, list and delete run on the caller's transaction, which must have set the principal's tenant (`erpcraft_auth::set_tenant`): Postgres's row-level security (#21) shows nothing of a tenant otherwise. The sweep works across tenants: it reads the queue through `attachment_sweep_next`, which lists every tenant's oldest pairs and runs only with no tenant set, and sweeps each pair in a transaction that sets that pair's tenant.

## When a record is deleted

The decision for #64: **an attachment goes with its record, and its content goes when nothing in its tenant uses it any more.**

- **Rows**: deleting a record deletes its attachment rows in the same statement, through the `attachment_delete_with_record` trigger every record table carries (Frappe's `remove_all` with `from_delete`). The link is polymorphic (record type and id), so no foreign key can hold it; instead, an attachment is refused unless its record type's table carries that trigger and the record exists, and the record is locked `FOR KEY SHARE` until the inserting transaction ends, as a foreign key would. So no row can name a record that is gone. `erpcraft-meta` emits the trigger after every table it generates for a record type that takes attachments (`RecordType::takes_attachments`: a standalone one other than `attachment`), in `create_tables` and in an `alter_tables` migration that adds a record type, so a new record type gets it without anyone adding it by hand; the generated SQL calls the trigger function `20261215100000_attachments.sql` created, so it runs after that migration. A table written by hand must still add it itself; `erpcraft-db`'s `tests/attachments.rs` fails while a platform record table lacks it. Renaming or dropping a record type leaves the attachment rows that name it as they are (see `erpcraft-meta`'s README).
- **Content**: every deleted attachment row queues its tenant and digest (`attachment_sweep_queue`). `AttachmentService::sweep` reads the oldest queued pairs of every tenant (`attachment_sweep_next`) and takes each in a transaction of its own at `READ COMMITTED` that sets the pair's tenant: it tries the advisory lock an upload of that content takes (busy: left queued), deletes the queue entry, then counts the rows of that tenant with that digest in a statement of its own, and removes the content from the store only if there are none, then commits. Frappe keeps a file while another File row has its hash, the same rule. Content is never removed inside the transaction that deleted the rows (it may still roll back).
  - Why the entry is deleted before the count: a delete of the last row that runs later queues the pair again. The queue's trigger inserts with `ON CONFLICT DO NOTHING`; an insert that meets the entry the sweep is deleting waits for the sweep's transaction and, once it commits, inserts a fresh entry. Clearing the entry after the count instead lost that delete: its insert found the entry still there and did nothing, the sweep then cleared it, and the content stayed in the store with no row and no entry, for good.
  - A row another transaction has deleted but not committed is still counted by the sweep's snapshot, and that delete's trigger may have found the entry and done nothing. So such a row (read from its `xmax` and `pg_xact_status`: in progress, or committed after the snapshot) makes the pair busy: the transaction rolls back and the entry stays for the next sweep. A delete that rolled back counts as a row that stays.
  - If removing the content fails, the transaction rolls back and the entry stays. A failure on one pair is counted (`SweepReport::failed`, the first kept in `first_error` for the caller to log) and the sweep goes on to the next. `sweep_until` asks a stop predicate before each pair, never inside one.
  - The content's lock lives only as long as the sweep's transaction, so nothing may end that transaction while the store removes the content: the sweep exempts its transaction from `idle_in_transaction_session_timeout` (`SET LOCAL ... = 0`), and a caller must never drop a sweep part way. An upload keeps the time-out: a session ended during its `put` only fails the upload and leaves content no row names, the harmless case.
  - `erpcraft-server` runs no sweep unless switched on (`ERPCRAFT_FILES_SWEEP=on`; off by default, for the case under "Not yet"): off, the rows are deleted and the contents queued, and nothing is removed from the store. Switched on, it runs the sweep on a task of its own after a transaction that deleted a file or a record commits (one at a time, the response not waiting for it, nothing cutting it short), and its clean-up job calls it after each run, with the job's stop signal; at shutdown it waits for both.
- Not kept with the audit trail yet: there is no audit log of deleted records to keep them with. When the audit log arrives, keeping the files of a deleted record for it is a change to this trigger and the sweep, decided then.
- Content left behind by a crash between storing it and the commit is not queued (the queue row would roll back too). It costs space, reaches nobody, and a later upload of the same content reuses it; finding it needs a listing of the store, left for later.

## Testing against a real S3 service

`tests/s3_service.rs` runs the S3 back end against a real S3-compatible service when every one of these is set, and otherwise prints that it was skipped and passes:

| Variable | What it holds |
|---|---|
| `ERPCRAFT_TEST_S3_ENDPOINT` | The service's URL, such as `https://nas.lan:9000` |
| `ERPCRAFT_TEST_S3_BUCKET` | A bucket the key may write to |
| `ERPCRAFT_TEST_S3_ACCESS_KEY_ID` | The access key id |
| `ERPCRAFT_TEST_S3_SECRET_ACCESS_KEY` | The secret access key |
| `ERPCRAFT_TEST_S3_REGION` | Optional; `us-east-1` when unset |
| `ERPCRAFT_TEST_S3_ALLOW_HTTP` | `1` allows a plain `http://` endpoint and a certificate that does not verify (self-signed on a LAN); unset, only verified HTTPS |

It uses path-style addressing (which TrueNAS, MinIO and similar services need), writes under a random key prefix, deletes what it wrote and never prints the credentials. CI sets none of these: there, the same calls run against `object_store`'s in-memory store (`the_object_store_interface_round_trips_in_memory` in `src/store/object.rs`), which tests ERPCraft's side of the interface but no S3 service.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/error.rs` | `FileError`: boundary refusals, permission refusals and not found kept apart, and failures |
| `src/digest.rs` | `Sha256Digest` and `ContentKey`, the storage key made of the tenant and the digest |
| `src/checks/mod.rs` | `check_upload`, `UploadLimits`, `CheckedFile`, `CheckError`, the default size limit (ported from Frappe's `file.py` and `file_manager.py`, MIT) |
| `src/checks/name.rs` | `check_file_name` and `NameError` (ported from Frappe's `file.py` and `utils.py`, MIT, and stricter) |
| `src/checks/kind.rs` | `FileKind`: the allow-list, extensions, media types and content signatures (ported from Frappe's `validate_file_extension`, MIT) |
| `src/store/mod.rs` | `ContentStore` and `StorageError` |
| `src/store/object.rs` | `ObjectContentStore`: the local folder, S3 and in-memory back ends over `object_store` |
| `src/store/s3.rs` | `S3Config` and `S3Credentials`, with credentials kept out of `Debug` |
| `src/service/mod.rs` | `AttachmentService`, `Upload`, `RecordRef`, `Attachment`, `Download`, and the permission check on the record |
| `src/service/upload.rs` | `upload`, in its crash-safe order (ported from Frappe's `file.py` and `file_manager.py`, MIT) |
| `src/service/read.rs` | `get`, `download`, `list`, and `content` (the content of an attachment `get` gave, with no database connection, so a slow store holds none) (ported from Frappe's `file.py`, MIT) |
| `src/service/remove.rs` | `delete` (ported from Frappe's `file.py` and `file_manager.py`, MIT) |
| `src/service/sweep.rs` | `sweep`, `sweep_until` and `SweepReport`: the queue entry taken first, the rows counted after, deletes still open left for the next sweep (ported from Frappe's `file.py` and `file_manager.py`, MIT) |
| `src/service/row.rs` | The shared SQL: loading rows, and the advisory lock on a tenant's content |
| `tests/s3_service.rs` | The S3 back end against a real service, when one is configured (see above) |

## Decisions

- `object_store` (Apache-2.0 OR MIT) for both back ends rather than a hand-written S3 client or the AWS SDK: one maintained interface, atomic puts, and a local back end that already writes through a staging file and a rename. Its S3 support is built with `ring` and `native-tls` instead of its `aws` feature, because that brings `aws-lc-sys`, whose licence includes OpenSSL's, which `deny.toml` does not allow. On Linux, `native-tls` links the system's OpenSSL, so building needs its headers (`libssl-dev`, `pkg-config`).
- The service is generic over its `ContentStore` rather than holding a trait object, so the trait's methods are plain `async` with no boxing.
- Permissions are decided on the record a file belongs to, not on the attachment record type: write to upload or delete, read to download or list, as Frappe's `has_permission` for File does. The attachment record type's rules (System Manager: read, delete, report) govern only the generic record API, through which nobody may create or change an attachment, since that would skip the checks and the store.
- `is_private` defaults to true and is stored, but grants nothing more when false: there are no public files yet.
- Not here (left out of #64): thumbnails, public links, folders, virus scanning, image metadata stripping, zip extraction, attachment limits per record, uploads streamed without holding the whole file in memory, and a listing of the store to find content a crash left behind.

## Not yet

- The content's lock lives only as long as the sweep's database session, and the store's delete is a request to another system. Anything that ends that session while the delete is in flight releases the lock with the delete still to land: the process killed outright, a database failover, `pg_terminate_backend`, a network cut between the server and Postgres. The same holds with the session intact when the store's delete comes back as an error or a time-out though the store goes on to apply it: the sweep rolls back and keeps the queue entry, the lock is released, and the delete is still to land. An upload of the same content in between can then take the lock, find the object, skip its `put` and commit, and the late delete loses that content. The sweep keeps its own side tight (its transaction is exempt from the idle time-out, and erpcraft-server never drops a pass part way), but closing the gap needs fencing in the store (a conditional delete, or a generation the delete must match), not in this change. Until then `erpcraft-server` removes nothing unless `ERPCRAFT_FILES_SWEEP=on`. What switching it on risks: the loss needs a store delete that lands after its lock is gone (a database session lost during it, or a delete the store applies after reporting an error or a time-out) plus an upload of identical content (the same tenant, the same bytes) before it lands; nothing else loses content. A late delete can land after its pass has ended, and stable database sessions alone do not prevent it. Switch it on only where losing that content is acceptable; otherwise leave it off, and content no row names only takes space.
- A queue entry whose sweep keeps failing (its content can't be removed from the store) stays queued and is tried again by every sweep, oldest first: enough of them at the head of the queue can fill a sweep's whole batch, so newer entries wait. Telling them apart (an attempt count or a back-off on the entry) needs a schema change, left for later.
