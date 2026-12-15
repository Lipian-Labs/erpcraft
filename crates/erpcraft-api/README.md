# erpcraft-api

The shapes ERPCraft's HTTP API puts on the wire (#13), shared by `erpcraft-server` and `erpcraft-client` so the two cannot drift. Data only: no I/O and no HTTP library, so it builds for native targets and `wasm32`.

## How it works

- **One envelope for every response.** `Envelope<T>` has `data`, `error` and `meta`, each always present and `null` when absent. A successful delete answers `204` with no body.
- **`Meta`** carries the request id (also in the `x-request-id` header) and, for a list, the next page's `cursor` and `has_more`.
- **`ApiError`** has a machine-readable `ErrorCode` (written `UPPER_SNAKE_CASE`), a message safe to show, and `details` naming the fields at fault. `ErrorCode::status` is the one HTTP status each code travels with.
- **`ListQuery`** is a list's query string: an opaque `cursor` and a `limit` (20 by default, 100 at most; a larger one is refused).
- **`Record`** is a JSON object keyed by field name: links carry the target's name, money is a decimal string, table fields are arrays of row objects.
- **Link ids (`LINKS_KEY`, #77).** A record whose record type has link fields carries `_links` next to its fields, and so does each row whose child record type has them: per link field, `{"id": <the linked record's id>, "name": <its name as read>}`, or `null` for an empty link. A write may send `_links` back as read: an entry whose `name` is the field's value, or that has no `name`, links to its `id` whatever that record is called by then, as long as the stored record already links to that id there (or the id's record is currently called what the field says); an entry whose `name` is not the field's value is ignored (the caller changed the link, so its name is looked up), and so is any id the stored record does not hold under another name, so ids cannot be tried in turn to learn which records exist. Without `_links` links are looked up by name, as before. A record's version is the record's own stored state: a linked record's rename changes the names a read shows, not the version, so a caller who wants its write to link to the records it read sends `_links` back. Field names start with a letter, so `_links` is never a field.
- **`AttachmentInfo`** is a file attached to a record as the attachment routes show it: id, name, file name, size, content type, SHA-256, whether it is private, and the record it belongs to. `ErrorCode::AttachmentsNotConfigured` (503) answers those routes on a server with no file store.
- **Record type descriptions** for the UI's generic screens: `RecordTypeSummary` (name, label, the path segment of its record routes, `RecordTypeKind` standalone or single, and the caller's `Rights` with those only owner rules grant) is one entry of `GET /api/v1/meta/record-types` (`RECORD_TYPES_PATH`); `RecordTypeDescription` (`record_type_path(name)`) adds the `ListView` (`null` for a single record type), the `FormView` and one `FieldAccess` per top-level field. The views mirror the JSON `erpcraft-meta`'s `list_view` and `form_view` write (`FieldKind`, `ListColumn`, `FormSection`, `FormField`), so the client reads them without depending on the record-type engine; the server checks in a test that both write the same JSON. A field type, record kind or right this crate does not know reads as `FieldKind::Unknown`, `RecordTypeKind::Unknown` or is ignored, and fields a later version adds have defaults, so server and client can be upgraded one at a time.
- **`SignInRequest`, `RefreshRequest`, `SessionResponse`** are the sign-in routes' bodies. Their `Debug` shows no field, since each holds a secret.
- **Header names:** `IDEMPOTENCY_KEY_HEADER` (every write carries one) and `REQUEST_ID_HEADER`, both at most `MAX_KEY_LENGTH` bytes. `TENANT_HEADER` names the caller's tenant on every request that carries a token, by its name percent-encoded: `encode_tenant_name` writes every UTF-8 byte outside RFC 3986's unreserved set (`A-Z a-z 0-9 - . _ ~`) as `%XX` in upper-case hex, `%` and space included, so any name fits a header (`Société Générale` goes as `Soci%C3%A9t%C3%A9%20G%C3%A9n%C3%A9rale`). A name of unreserved characters only looks the same as before; a space is now `%20`. `decode_tenant_name` is strict: a `%` without two hex digits after it, a byte that should have been escaped, or escapes that are not UTF-8 give `InvalidTenantHeader`, never the value as it is. Sign-in's body and the change feed's `auth` message carry the name in JSON as it is.
- **`RecordVersion`** is a stored record's version, an opaque token of at most `MAX_VERSION_LENGTH` bytes that needs no escaping in a header: the server sends it as a strong entity tag in `ETAG_HEADER` with every answer that carries one record (a read, a create, a replace, an update), and a write (`PUT`, `PATCH`, `DELETE`) may send it back in `IF_MATCH_HEADER`, to be refused with `ErrorCode::PreconditionFailed` (412) and nothing changed if the record has another version since. It changes on every stored change of the record, child rows included, and never repeats; it does not change when a record it links to is renamed (send `_links` back to keep the links read); a client compares it and sends it back, nothing else. Read from JSON it goes through `RecordVersion::new`, so a token `new` refuses (empty, too long, other characters) fails to deserialize (`InvalidVersion`).

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: `Record`, the header names, re-exports |
| `src/attachments.rs` | The attachment routes' shapes: `AttachmentInfo` (a file's metadata), `UploadQuery` (`?file_name=`), `ATTACHMENTS_SEGMENT`, `FILES_PATH` and `CONTENT_SEGMENT` |
| `src/changes.rs` | The change feed's WebSocket messages: `ClientMessage`, `ServerMessage`, `Target`, `Change`, `Operation`, `FeedCursor` |
| `src/envelope.rs` | `Envelope`, `Meta` |
| `src/error.rs` | `ApiError`, `ErrorDetail`, `ErrorCode` and its HTTP status |
| `src/links.rs` | `LINKS_KEY`, the key of a record's and a row's link ids, and the rules a write follows for them |
| `src/history.rs` | A record's history route: `HistoryEntry` (with `agent_key_id`, the agent key a change came through, `null` when none), `HistoryActor`, `HISTORY_SEGMENT` |
| `src/meta.rs` | The record type descriptions: `RecordTypeSummary`, `RecordTypeDescription`, `RecordTypeKind`, `Rights`, `FieldAccess`, `RECORD_TYPES_PATH` and `record_type_path` |
| `src/views.rs` | The list and form views on the wire: `ListView`, `ListColumn`, `FormView`, `FormSection`, `FormField`, `FieldKind` (with `Unknown` for a newer server's field types) |
| `src/list.rs` | `ListQuery`, `DEFAULT_LIMIT`, `MAX_LIMIT` |
| `src/session.rs` | The sign-in routes' bodies |
| `src/tenant.rs` | `TENANT_HEADER` and the tenant name's form in it: `encode_tenant_name`, `decode_tenant_name` (percent-encoded UTF-8) and `InvalidTenantHeader`, with their tests |
| `src/version.rs` | `RecordVersion` (made from a token, read from one strong entity tag or from JSON only when valid, written back as one), `InvalidVersion`, `ETAG_HEADER`, `IF_MATCH_HEADER` and `MAX_VERSION_LENGTH` |
| `src/users.rs` | The user administration routes' bodies: `NewUserRequest`, `PasswordRequest` (the new password, and the current one a user changing their own must give), `UserType`, and the `PASSWORD_SEGMENT` and `DISABLE_SEGMENT` of their paths; `Debug` shows no password |

## Decisions

- Times are ISO 8601 strings in UTC, not a time type: the crate stays free of a time library, and each side formats and parses with its own.
- The view types are mirrored here rather than taken from `erpcraft-meta` with `Deserialize` added: the client would otherwise depend on the record-type engine (DDL, migrations, naming), which it has no use for. The price is two definitions of one shape; the server's test that both write the same JSON for every platform record type keeps them together.
- A `limit` over the maximum is an error, not silently cut: a client that asks for 500 and gets 100 would think it has everything.
- The tenant header carries the tenant's name percent-encoded rather than the tenant's id: the name is what people type and what sign-in takes, and an id would need handing back at sign-in and keeping in every client. The encoder is our own (a dozen lines) rather than the `percent-encoding` crate, whose decoder passes a malformed `%` through instead of refusing it, so the crate keeps no dependency beyond serde. There is no fallback to the raw form: no deployed client sends one.
