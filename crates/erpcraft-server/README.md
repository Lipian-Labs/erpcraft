# erpcraft-server

ERPCraft's HTTP API (#13), over Axum: every record type's routes, generated from `erpcraft-meta`'s route descriptions, sign-in, request ids, idempotent writes, rate limits, health and readiness. A library (`app`, `AppState`, `Config`) and a thin binary (`src/main.rs`). The record work itself is `erpcraft-records`'; sign-in is `erpcraft-auth`'s; the wire shapes are `erpcraft-api`'s.

## How it works

- **Routes from data.** At start, `erpcraft_meta::routes(platform_schema)` becomes a route table keyed by path template (`src/records/table.rs`): the record type, how the path names a record (by name, by `by-id/{id}`, or a single record type's one record), and each operation's success status. Each path is mounted with one generic handler per operation (`src/records/mount.rs`); a handler finds its record type from the matched path. No code knows any one record type.
- **One response shape.** Every body is an `erpcraft_api::Envelope`, errors included. Every failure is a `ServerError`, and `src/respond/map.rs` is the one place it becomes what the client sees (one function per error type under `api_error`); the status is always `ErrorCode::status()`. `Database`, `Schema` and unknown errors are `INTERNAL` with a fixed message; the database out of reach (pool timeout, I/O, connection SQLSTATEs, a standby refusing writes) is `UNAVAILABLE`. The cause chain is logged once, with the request id, through `tracing`. The edge layer (`src/edge/layer.rs`) rewrites anything else (Axum's own 404 and 405, extractor rejections, a caught panic's 500) into an envelope, keeping a 405's `Allow`.
- **Request id.** Every response carries `x-request-id` and the same value in `meta.request_id`: the client's own value when it is 1 to 128 bytes of visible ASCII, otherwise 16 random bytes in hexadecimal.
- **Authentication.** `Authorization: Bearer <token>` with the tenant's name in `x-tenant`: erpcraft-auth looks every token up within one tenant, so the tenant must be named. The token's prefix says whether it is an access token (`kat_`) or an API key (`kak_`), and `AuthService::authenticate` or `authenticate_api_key` returns the `Principal`. Every refusal (no header, no tenant, an unknown tenant, a refresh token, an expired, revoked or unknown token) reads the same. Permission refusals from the store are `FORBIDDEN`, missing records `NOT_FOUND`, as the store tells them apart.
- **Reads** run in a `REPEATABLE READ, READ ONLY` transaction, so the store's queries share one snapshot.
- **Writes** need an `idempotency-key` header (1 to 128 bytes of visible ASCII), or are refused with `IDEMPOTENCY_KEY_REQUIRED`. Each runs in one transaction whose first statement is `SET TRANSACTION ISOLATION LEVEL SERIALIZABLE`: claim the key (insert its row with the SHA-256 of method, path and query, and body, per tenant and user), make the change through the store (which checks permissions and writes the audit row on the same connection), store the response (status, `data`, `Location`) on the key's row, commit. A retry with the same key and request gets the stored response, marked `idempotency-replayed: true`, with nothing run again; the same key with another request is `IDEMPOTENCY_KEY_REUSED`. Two requests with one key at once: the second waits on the first's row, then fails its serializable insert, and its retry replays. A serialization failure or deadlock, from the store or from the commit, runs the whole transaction again: 5 attempts in all, waiting 10, 20, 40 and 80 ms plus up to as much again of random jitter (`RetryPolicy`), then `UNAVAILABLE`.
- **Rate limits** are counters in Postgres (`api_rate_limits`), one per bucket and fixed one-minute window, stepped by one `INSERT ... ON CONFLICT ... DO UPDATE SET hits = hits + 1 RETURNING` outside any write's transaction, so refused and rolled-back requests count. 60 a minute per client address for the sign-in routes and for requests with refused credentials, 600 per principal, 30 writes per principal (the defaults in `src/config/limits.rs`; `Config::rate_limits` overrides them). Over the limit is `RATE_LIMITED` with `Retry-After`. Every gated response carries `X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset` (seconds until the window ends) of its tightest bucket. erpcraft-auth's own sign-in limits (per account, per address) apply too.
- **Security headers** on every response: `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `X-Frame-Options: DENY`.
- **Limits on everything:** the request timeout (30 s; the request's work is dropped, and whether a write was kept is unknown, since the timeout may fire while `COMMIT`'s reply is awaited: the caller retries it with the same idempotency key, which is safe because the change and its stored response commit together), the body limit (1 MiB, `PAYLOAD_TOO_LARGE`), the pool's acquire timeout (5 s), Postgres's `statement_timeout` (20 s) and `idle_in_transaction_session_timeout` (60 s).

## Routes

| Method and path | What it does |
|---|---|
| `GET /api/v1/<plural>` | List, `?cursor=…&limit=…` (20 by default, 1 to 100), in id order; `meta.cursor` and `meta.has_more` |
| `POST /api/v1/<plural>` | Create; `201` with `Location` naming the by-name path |
| `GET`, `PUT`, `PATCH`, `DELETE /api/v1/<plural>/{name}` | Read, replace, update, delete one record by name; delete answers `204` with no body |
| `GET`, `PUT`, `PATCH`, `DELETE /api/v1/<plural>/by-id/{id}` | The same, by numeric id |
| `GET`, `PUT /api/v1/<single>` | A single record type's one record (`/api/v1/tenant-settings`) |
| `POST /api/v1/auth/sign-in` | `SignInRequest` (the tenant by name) gives a `SessionResponse` |
| `POST /api/v1/auth/refresh` | `RefreshRequest`, with `x-tenant`, gives a new pair |
| `POST /api/v1/auth/sign-out` | The bearer token (access or refresh) with `x-tenant`; revokes the session; `204` |
| `GET /healthz` | The process is up; never touches the database |
| `GET /readyz` | `SELECT` within 2 s of the newest applied migration, at least the newest this binary embeds; `503 UNAVAILABLE` otherwise |

The sign-in routes need no idempotency key (each issues new tokens; signing out twice changes nothing). Health and readiness need no credentials and are not rate-limited. Times are ISO 8601 in UTC to the second (`2026-01-15T09:30:00Z`), made with jiff from erpcraft-auth's microsecond timestamps, the fraction cut off.

## Configuration

The binary reads the environment. The database URL holds a password: it is never logged, and `Settings`' `Debug` hides it.

| Variable | Default | What it sets |
|---|---|---|
| `ERPCRAFT_DATABASE_URL` | (required) | The Postgres URL of the server's login role; it may ask for TLS (`sslmode=require` or `verify-full`, through the platform's TLS, native-tls) |
| `ERPCRAFT_LISTEN` | `127.0.0.1:8080` | Where to listen |
| `ERPCRAFT_DATABASE_ROLE` | none | A role each connection switches to when it opens (`erpcraft_app`), for a login role that is a member without inheriting it |
| `ERPCRAFT_DATABASE_MAX_CONNECTIONS` | `10` | The pool's size, 1 or more (`PoolSettings::max_connections` is a `NonZeroU32`) |
| `ERPCRAFT_REQUEST_TIMEOUT_SECS` | `30` | The request timeout |
| `ERPCRAFT_LOG` | `info` | The log filter (`tracing_subscriber::EnvFilter`) |

The binary never runs migrations: they run once, as their own step, before servers start (`docs/plan.md`, "Deployment and high availability"); `/readyz` stays `503` until they have. It stops on Ctrl-C or SIGTERM, finishing the requests in flight.

## Failover

- The server holds no state between requests: sessions, idempotency keys and rate-limit counters are rows in Postgres, so any server can answer any request.
- The pool opens connections lazily (the server starts while the database is away), tests each connection before a request gets it (one cut by a failover is replaced, not handed out), waits a bounded time for one, renews connections every 30 minutes, and lets Postgres end statements that run too long and transactions left idle.
- A write whose commit outcome is unknown (the connection dropped during `COMMIT`) answers `UNAVAILABLE`, and the client retries it with the same idempotency key: if the commit happened, the retry replays its response; if not, the write runs once now. No posting is lost or repeated.
- A standby that refuses a write after a switch (`25006`) is `UNAVAILABLE` too, and retried the same way.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | Crate root: documentation and re-exports |
| `src/main.rs` | The binary: settings from the environment, logging, the pool, serving, graceful shutdown |
| `src/app/mod.rs` | Re-exports the app |
| `src/app/state.rs` | `AppState` (pool, sign-in service, record store, route table, config) and `StartError` |
| `src/app/router.rs` | `app`: the routes, the gates and the layers |
| `src/config/mod.rs` | Re-exports the configuration |
| `src/config/limits.rs` | `RateLimits`, `RetryPolicy` and their defaults |
| `src/config/settings.rs` | `Config`, `PoolSettings` and their defaults |
| `src/config/env.rs` | `Settings` from the environment, `SettingsError` |
| `src/edge/mod.rs` | Re-exports the edge layer |
| `src/edge/layer.rs` | The edge layer: request id, timeout, envelopes for bare responses, response headers; the panic response |
| `src/edge/request_id.rs` | `RequestId` and the visible-key rule shared with idempotency keys |
| `src/respond/mod.rs` | Re-exports the response builders |
| `src/respond/error.rs` | `ServerError`, with its causes |
| `src/respond/map.rs` | `api_error`: the one mapping from every error to what the client sees |
| `src/respond/reply.rs` | Envelope responses, error responses and their logging |
| `src/db/mod.rs` | Re-exports the database helpers |
| `src/db/pool.rs` | `connect_lazy`: the self-healing pool |
| `src/db/transaction.rs` | Serializable and read-only transactions, the retry wait |
| `src/db/sqlstate.rs` | Serialization failures and unavailability by SQLSTATE |
| `src/auth/mod.rs` | Re-exports authentication |
| `src/auth/bearer.rs` | The bearer token, verified through erpcraft-auth |
| `src/auth/tenant.rs` | The tenant a request names in `erpcraft_api::TENANT_HEADER`, looked up by name |
| `src/auth/routes.rs` | Sign-in, refresh and sign-out |
| `src/auth/time.rs` | ISO 8601 times from erpcraft-auth's timestamps |
| `src/rate_limit/mod.rs` | Re-exports the gates |
| `src/rate_limit/counter.rs` | Buckets, the counter statement, `RateStatus` and its headers |
| `src/rate_limit/gate.rs` | The record gate (authentication and the principal's limits) and the address gate |
| `src/idempotency/mod.rs` | Re-exports idempotency |
| `src/idempotency/key.rs` | `IdempotencyKey` and the request hash |
| `src/idempotency/store.rs` | Claiming a key, saving and replaying its response, `REPLAYED_HEADER` |
| `src/records/mod.rs` | Re-exports the record routes |
| `src/records/table.rs` | `RouteTable` and `RouteTarget` |
| `src/records/mount.rs` | One method router per path, one handler per operation |
| `src/records/context.rs` | `RecordContext`: what every record handler starts from |
| `src/records/read.rs` | List and read |
| `src/records/write.rs` | Create, replace, update and delete: the idempotent, retried transaction |
| `src/records/location.rs` | The `Location` of a created record |
| `src/health/mod.rs` | Re-exports the health routes |
| `src/health/handlers.rs` | `/healthz` and `/readyz` |
| `tests/common/mod.rs` | The fixture: a migrated database (erpcraft-db's helper, included unchanged), the app as the application role, users with roles and API keys, requests through the router in-process |
| `tests/records_api.rs` | Every operation end to end on Company, Currency and Tenant Settings, and a refused request for each kind of default rule |
| `tests/writes_api.rs` | Idempotency: no key, a replayed retry, a reused key, concurrent requests, a failed write, a replayed delete, keys per user |
| `tests/auth_api.rs` | Sign-in, refresh, sign-out and their refusals |
| `tests/edge_api.rs` | Envelopes and request ids for each error class, security headers, rate limits, health and readiness |

## Running the tests

The Postgres tests are built only with the `postgres-tests` feature and need `ERPCRAFT_TEST_DATABASE_URL`, as erpcraft-db's do (each test makes, migrates and drops its own database):

```sh
ERPCRAFT_TEST_DATABASE_URL=postgres://postgres@localhost:55432/postgres cargo test -p erpcraft-server --features postgres-tests
```

## Decisions

- **A failed write's response is not stored.** The key's claim, the change and the response commit together, so any failure rolls back the claim too: nothing was applied, and a retry runs again (a corrected request may take the key). Only successful responses are replayed. A key never stands claimed without a response, so nothing blocks a retry.
- **Keys expire after 24 hours** (`Config::idempotency_lifetime`); an expired key is taken over by the next request. Clean-up query, for a job acting as the owner: `DELETE FROM api_idempotency_keys WHERE expires_at <= now();` and for counters `DELETE FROM api_rate_limits WHERE window_start < now() - interval '1 hour';`.
- **A replay carries its own request id** in the header and in `meta`, and the stored `data`, status and `Location`.
- **The tenant is named in a header**, because erpcraft-auth finds tokens within a tenant (its README, "Decisions"). Header values are visible ASCII, so a tenant name outside ASCII can't be sent yet.
- **An unknown tenant at sign-in reads as invalid credentials**; it skips the password hash, so it answers faster than a wrong password (no attempt can be recorded for a tenant that does not exist).
- **The client address is the connection's peer**, never `X-Forwarded-For`.
- **The rate-limit window follows the database's clock**, so servers with drifting clocks count alike; `X-RateLimit-Reset` is in seconds from now.
- **Readiness reads `_sqlx_migrations`** (the migration grants the application role `SELECT` on it), so a server ahead of its database stays out of rotation.
- A lock reported by erpcraft-auth's sign-in becomes `RATE_LIMITED` with `Retry-After` measured from the clock the sign-in service reads (`AppState::with_clock` hands both the same one; `AppState::new` uses the system clock), so a test's fake clock and the header agree.
- **A record the user may not read reads as missing.** A read of one record (by name, by id, or a single record type's) that the permission check refuses is answered exactly as a record that does not exist: 404 `NOT_FOUND`, "No such record.", so a refusal never tells the client the record is there. The refusal goes to the log only, at debug level with the request id like every other 4xx. A refused list and a refused write stay 403 `FORBIDDEN`: neither names one record.
- **Replays do not check permissions again.** A replay returns the stored response even if the user has lost read access since the write. It stays that way: a replay is only for the same tenant and user, with a byte-identical request, within the key's 24-hour life, and it hands back what that user was already sent.

## Not yet

- A trusted-proxy setting, so a deployment behind a reverse proxy can take the client address from a forwarded header it trusts; until then every request behind a proxy shares the proxy's address limit.
- The clean-up job for expired idempotency keys and old rate-limit windows (the queries are above; the indexes are in place).
- CORS: the browser UI decides its origins; the browser test of the client settles the headers (issue #48).
- A test that connects to Postgres over TLS: `sslmode=require` and `verify-full` build but nothing connects that way yet (issue #47).
- Deleting a record through the API can leave its attachments' content queued for erpcraft-files' sweep, and nothing in this server runs the sweep: the sweeper needs a consumer (issue #45).
- The change feed (WebSocket), background jobs and the history route of the audit log.
- Tenant names outside ASCII in `x-tenant`.
