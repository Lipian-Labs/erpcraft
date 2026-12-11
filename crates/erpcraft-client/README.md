# erpcraft-client

A typed client for ERPCraft's HTTP API (#13), for native programs and the browser (`wasm32-unknown-unknown`). It speaks the shapes `erpcraft-api` defines, so it cannot drift from the server, and depends on no server crate, database or async runtime of its own.

## How it works

- **`Client::new(base_url)`** checks the URL (absolute `http` or `https`, no query or fragment; a path prefix is kept) and builds one reqwest client; clones share its connection pool and the credentials.
- **Credentials.** `sign_in(SignInRequest)` posts to `/api/v1/auth/sign-in` and keeps the session's tokens and the tenant its body named; `refresh()` posts the refresh token to `/api/v1/auth/refresh` and keeps the new pair; `sign_out()` posts to `/api/v1/auth/sign-out` and forgets the credentials whatever the answer. `with_api_key(tenant, key)` signs with an API key instead (signing out then only forgets it). Every signed call carries `Authorization: Bearer <token or key>` and the tenant's name in `erpcraft_api::TENANT_HEADER`; a refresh carries the tenant header alone, sign-in neither.
- **Records, untyped.** `list(path, &ListQuery)`, `create`, `read`, `replace` (`PUT`), `update` (`PATCH`) and `delete` on `/api/v1/<path>`, with a record named by `RecordRef::Name` (`/api/v1/<path>/<name>`, the name percent-encoded as one segment) or `RecordRef::Id` (`/api/v1/<path>/by-id/<id>`); `read_single` and `replace_single` for a single record type at `/api/v1/<path>`. A list gives a `Page` (records and the next cursor), a write a `Written` (the record as stored, and whether the server replayed an earlier answer: `idempotency-replayed: true`).
- **Records, typed.** `client.records::<T>()` for a `T: ApiRecord` (`Serialize + DeserializeOwned`, with `const PATH`) gives the same routes reading and writing `T`; `update` takes an untyped `Record`, since a change names only some fields.
- **Idempotent writes.** Every call but a `GET` carries an `idempotency-key`: 128 random bits as 32 hex digits, made once per call (`getrandom`) and sent unchanged on every retry, so a retry cannot apply a change twice.
- **Retries.** Only a connection that could not be made, `503` and `429` are retried. The wait doubles from 200 ms up to 5 s, three retries by default; a `Retry-After` in seconds is honoured up to 30 s, and one asking more ends the retries with the error. All in integer milliseconds. `RetryPolicy::NONE` never retries.
- **Timeouts.** Each try has a timeout on native targets (30 s by default, `with_timeout`). In a browser reqwest's `fetch` transport takes none here; a try lasts as long as the browser allows.
- **Errors.** `ClientError::Api` holds the server's `ApiError` (code, message, fields at fault), the HTTP status and the request id; `Http` is a failure without the API's envelope (a proxy's 502); `Decode` a success that is not the envelope expected; `Transport` no answer at all; `Convert` a typed record that is not a JSON object or does not read back; `InvalidBaseUrl`, `InvalidPath` and `NotSignedIn` the client's own refusals; `Random` no random bytes for a key.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/client.rs` | `Client`: base URL, credentials, sign-in, refresh, sign-out, and the call every route goes through |
| `src/credentials.rs` | The credentials kept between calls, with a `Debug` that shows no secret |
| `src/records.rs` | The record routes, untyped; `Page`, `Written` |
| `src/typed.rs` | `ApiRecord`, `TypedRecords`: the record routes for a struct |
| `src/path.rs` | `RecordRef`, the API's paths, percent-encoding, list query strings |
| `src/wire.rs` | A call's headers, and an answer decoded into data or a `ClientError` (no network) |
| `src/transport.rs` | Sending over reqwest with retries, timeouts and the wait between tries, per target |
| `src/retry.rs` | `RetryPolicy`: what is retried and how long to wait |
| `src/key.rs` | Idempotency keys |
| `src/error.rs` | `ClientError` |

## Building for the browser

The crate builds for `wasm32-unknown-unknown` with no feature to turn on: the target's dependencies choose reqwest's `fetch` transport, `getrandom`'s `wasm_js` backend (the Web Crypto API) and `gloo-timers` for the wait between retries. Depending on getrandom's version, the `wasm_js` backend may also need `--cfg getrandom_backend="wasm_js"` in `RUSTFLAGS` for that target.

## Decisions

- No reqwest `json` or `query` features: bodies are written with `serde_json` and query strings here, so the request is the same data on both targets and testable without a network.
- Native TLS is the platform's (`native-tls`), as in `erpcraft-files`, so the workspace builds one TLS stack.
- The wait between retries uses tokio's timer on native targets, which reqwest's native transport already runs on; the crate starts no runtime, the caller's drives it.
- Record names that are empty, `.` or `..` cannot travel as a path segment (URL parsers fold dot segments away even percent-encoded); such records are reached by id.
- The HTTP-date form of `Retry-After` is not read (that would need a clock); the client then waits its own backoff.

## Not yet

- Refreshing the session by itself when the access token expires: the caller calls `refresh` on `UNAUTHENTICATED` or before `access_expires_at`.
- List filters and sorting, record history, files and reports, as the server gains them.
