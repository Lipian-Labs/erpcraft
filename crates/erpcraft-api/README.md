# erpcraft-api

The shapes ERPCraft's HTTP API puts on the wire (#13), shared by `erpcraft-server` and `erpcraft-client` so the two cannot drift. Data only: no I/O and no HTTP library, so it builds for native targets and `wasm32`.

## How it works

- **One envelope for every response.** `Envelope<T>` has `data`, `error` and `meta`, each always present and `null` when absent. A successful delete answers `204` with no body.
- **`Meta`** carries the request id (also in the `x-request-id` header) and, for a list, the next page's `cursor` and `has_more`.
- **`ApiError`** has a machine-readable `ErrorCode` (written `UPPER_SNAKE_CASE`), a message safe to show, and `details` naming the fields at fault. `ErrorCode::status` is the one HTTP status each code travels with.
- **`ListQuery`** is a list's query string: an opaque `cursor` and a `limit` (20 by default, 100 at most; a larger one is refused).
- **`Record`** is a JSON object keyed by field name: links carry the target's name, money is a decimal string, table fields are arrays of row objects.
- **`AttachmentInfo`** is a file attached to a record as the attachment routes show it: id, name, file name, size, content type, SHA-256, whether it is private, and the record it belongs to. `ErrorCode::AttachmentsNotConfigured` (503) answers those routes on a server with no file store.
- **`SignInRequest`, `RefreshRequest`, `SessionResponse`** are the sign-in routes' bodies. Their `Debug` shows no field, since each holds a secret.
- **Header names:** `IDEMPOTENCY_KEY_HEADER` (every write carries one) and `REQUEST_ID_HEADER`, both at most `MAX_KEY_LENGTH` bytes. `TENANT_HEADER` names the caller's tenant on every request that carries a token.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: `Record`, the header names, re-exports |
| `src/attachments.rs` | The attachment routes' shapes: `AttachmentInfo` (a file's metadata), `UploadQuery` (`?file_name=`), `ATTACHMENTS_SEGMENT`, `FILES_PATH` and `CONTENT_SEGMENT` |
| `src/changes.rs` | The change feed's WebSocket messages: `ClientMessage`, `ServerMessage`, `Target`, `Change`, `Operation`, `FeedCursor` |
| `src/envelope.rs` | `Envelope`, `Meta` |
| `src/error.rs` | `ApiError`, `ErrorDetail`, `ErrorCode` and its HTTP status |
| `src/history.rs` | A record's history route: `HistoryEntry`, `HistoryActor`, `HISTORY_SEGMENT` |
| `src/list.rs` | `ListQuery`, `DEFAULT_LIMIT`, `MAX_LIMIT` |
| `src/session.rs` | The sign-in routes' bodies |
| `src/users.rs` | The user administration routes' bodies: `NewUserRequest`, `PasswordRequest` (the new password, and the current one a user changing their own must give), `UserType`, and the `PASSWORD_SEGMENT` and `DISABLE_SEGMENT` of their paths; `Debug` shows no password |

## Decisions

- Times are ISO 8601 strings in UTC, not a time type: the crate stays free of a time library, and each side formats and parses with its own.
- A `limit` over the maximum is an error, not silently cut: a client that asks for 500 and gets 100 would think it has everything.
