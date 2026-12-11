# erpcraft-client

A typed client for ERPCraft's HTTP API (#13), for native programs and the browser (`wasm32-unknown-unknown`). It speaks the shapes `erpcraft-api` defines, so it cannot drift from the server, and depends on no server crate, database or async runtime of its own.

## How it works

- **`Client::new(base_url)`** checks the URL (absolute `https`, or plain `http` only to `localhost`, `127.0.0.1` or `[::1]`; no query or fragment; a path prefix is kept) and builds one reqwest client that follows no redirect, so a token never travels to another host or scheme; clones share its connection pool and the credentials. `Client::new_insecure_http` also takes plain `http` to other hosts, for a network the caller trusts. In a browser `fetch` follows redirects itself (reqwest offers no policy there) and drops `Authorization` on a redirect to another origin.
- **Credentials.** `sign_in(SignInRequest)` posts to `/api/v1/auth/sign-in` and keeps the session and the tenant its body named; `refresh()` posts the refresh token to `/api/v1/auth/refresh` and keeps the new pair; `with_api_key(tenant, key)` signs with an API key instead. Refreshes run one at a time across clones (an async mutex from `futures-util`, which needs no runtime and builds for wasm32): one that waited while another refreshed returns that pair instead of spending the same refresh token again, which erpcraft-auth would treat as reuse and answer by revoking the session. Every change of the credentials starts a new generation, and a refresh installs its pair only if the generation is the one it started from, so a sign-in, sign-out or API key that came meanwhile wins (`CredentialsChanged`). A waiting refresh uses another's pair only if it rotated the same session: a lineage, changed by sign-in, sign-out and an API key and kept by a rotation, tells them apart, and a waiter whose session a new sign-in replaced gets `CredentialsChanged`. When a refresh may have reached the server but its answer did not arrive whole (no answer after sending, an answer over the limit or unreadable, a server failure), the server may have rotated the token, so the session is marked before the next refresh's turn and refreshing it gives `RefreshSpent` without asking the server; sign in again. Only a request certainly never sent (natively: it could not be built or no connection was made; in a browser, where `fetch` reports every network failure alike, only one that could not be built) or a refusal from the server itself leaves the token usable. Every signed call carries `Authorization: Bearer <token or key>` and the tenant's name in `erpcraft_api::TENANT_HEADER`; a refresh carries the tenant header alone, sign-in neither.
- **Records, untyped.** `list(path, &ListQuery)`, `create`, `read`, `replace` (`PUT`), `update` (`PATCH`) and `delete` on `/api/v1/<path>`, with a record named by `RecordRef::Name` (`/api/v1/<path>/<name>`, the name percent-encoded as one segment) or `RecordRef::Id` (`/api/v1/<path>/by-id/<id>`); `read_single` and `replace_single` for a single record type at `/api/v1/<path>`. A list gives a `Page` (records and the next cursor), a write a `Written` (the record as stored, and whether the server replayed an earlier answer: `idempotency-replayed: true`).
- **Records, typed.** `client.records::<T>()` for a `T: ApiRecord` (`Serialize + DeserializeOwned`, with `const PATH`) gives the same routes reading and writing `T`; `update` takes an untyped `Record`, since a change names only some fields.
- **Idempotent writes.** Every record call but a `GET` carries an `idempotency-key` (the sign-in routes take none: the server's `auth/routes.rs`): 128 random bits as 32 hex digits, made once per call (`getrandom`) and sent unchanged on every retry, so a retry cannot apply a change twice. A write that failed after its key was assigned carries that key (`ClientError::idempotency_key`; a failure before that, such as a record that does not serialize, an invalid path, no credentials or no random bytes, has none), including one whose answer came but could not be read (`Decode`, `Convert`), since its change may be committed; a `Written` carries it too; `client.with_idempotency_key(key)` gives a clone whose record writes, typed or not, send that key, so the same change can be sent again later and is applied at most once. `IdempotencyKey::parse` takes back a kept key.
- **Sign-out.** `sign_out()` forgets the credentials here in every case, then asks the server to end the session. Unless the server answered with a refusal (it was not sent, not answered, or the server failed), it returns `SignOutIncomplete` with a `Revocation` (its `Debug` shows only the tenant) to pass to `revoke` later.
- **Retries.** Only a connection that could not be made, `503` and `429` are retried. The wait doubles from 200 ms up to 5 s, three retries by default; a `Retry-After` in seconds is honoured up to 30 s, and one asking more ends the retries with the error. All in integer milliseconds. `RetryPolicy::NONE` never retries.
- **Timeouts and limits.** Each try has a timeout on native targets (30 s by default, `with_timeout`). In a browser reqwest's `fetch` transport takes none here; a try lasts as long as the browser allows. An answer body is read up to `DEFAULT_MAX_BODY` (8 MiB, `with_max_body`): natively chunk by chunk, stopping as soon as it passes the limit; in a browser reqwest gives the body only whole, so a larger announced `Content-Length` is refused before reading and anything else is checked once read. A wait between retries in a browser is split into timers of at most `u32::MAX` milliseconds, the most `gloo-timers` takes without panicking.
- **Errors.** `ClientError::Api` holds the server's `ApiError` (code, message, fields at fault), the HTTP status, the request id and a write's key; `Http` is a failure without the API's envelope (a proxy's 502); `Decode` a success that is not the envelope expected; `Transport` no answer at all; `BodyTooLarge` an answer over the limit; `Convert` a typed record that is not a JSON object or does not read back; `RefreshSpent` a session whose refresh token a lost refresh may have spent; `InvalidBaseUrl`, `InsecureBaseUrl`, `InvalidPath`, `InvalidIdempotencyKey` and `NotSignedIn` the client's own refusals; `CredentialsChanged` and `SignOutIncomplete` from the session calls; `Random` no random bytes for a key.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/client.rs` | `Client`: base URL checks, the HTTP client, settings, and the call every route goes through |
| `src/session.rs` | Sign-in, refresh (one at a time across clones), sign-out, `revoke`, `Revocation` |
| `src/credentials.rs` | The credentials kept between calls and their generation, with a `Debug` that shows no secret |
| `src/records.rs` | The record routes, untyped; `Page`, `Written` |
| `src/typed.rs` | `ApiRecord`, `TypedRecords`: the record routes for a struct |
| `src/path.rs` | `RecordRef`, the API's paths, percent-encoding, list query strings |
| `src/wire.rs` | A call's headers, and an answer decoded into data or a `ClientError` (no network) |
| `src/transport.rs` | Sending over reqwest with retries, timeouts, the body limit and the wait between tries, per target |
| `src/retry.rs` | `RetryPolicy`: what is retried and how long to wait |
| `src/key.rs` | `IdempotencyKey` |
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
- The client is built for the browser but not yet run there; the browser test is issue #48.
