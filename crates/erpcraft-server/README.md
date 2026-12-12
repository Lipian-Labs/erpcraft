# erpcraft-server

ERPCraft's HTTP API (#13), over Axum: every record type's routes, generated from `erpcraft-meta`'s route descriptions, user administration, sign-in, request ids, idempotent writes, rate limits, health and readiness, and the change feed (#14), a WebSocket that tells signed-in users which records changed. A library (`app`, `AppState`, `Config`) and a thin binary (`src/main.rs`). The record work itself is `erpcraft-records`'; sign-in is `erpcraft-auth`'s; the wire shapes are `erpcraft-api`'s.

## How it works

- **Routes from data.** At start, `erpcraft_meta::routes(platform_schema)` becomes a route table keyed by path template (`src/records/table.rs`): the record type, how the path names a record (by name, by `by-id/{id}`, or a single record type's one record), and each operation's success status. Each path is mounted with one generic handler per operation (`src/records/mount.rs`); a handler finds its record type from the matched path. No code knows any one record type.
- **One response shape.** Every body is an `erpcraft_api::Envelope`, errors included. Every failure is a `ServerError`, and `src/respond/map.rs` is the one place it becomes what the client sees (one function per error type under `api_error`); the status is always `ErrorCode::status()`. `Database`, `Schema` and unknown errors are `INTERNAL` with a fixed message; the database out of reach (pool timeout, I/O, connection SQLSTATEs, a standby refusing writes) is `UNAVAILABLE`. The cause chain is logged once, with the request id, through `tracing`. The edge layer (`src/edge/layer.rs`) rewrites anything else (Axum's own 404 and 405, extractor rejections, a caught panic's 500) into an envelope, keeping a 405's `Allow`.
- **Request id.** Every response carries `x-request-id` and the same value in `meta.request_id`: the client's own value when it is 1 to 128 bytes of visible ASCII, otherwise 16 random bytes in hexadecimal.
- **Authentication.** `Authorization: Bearer <token>` with the tenant's name in `x-tenant`: erpcraft-auth looks every token up within one tenant, so the tenant must be named. The token's prefix says whether it is an access token (`kat_`) or an API key (`kak_`), and `AuthService::authenticate` or `authenticate_api_key` returns the `Principal`. Every refusal (no header, no tenant, an unknown tenant, a refresh token, an expired, revoked or unknown token) reads the same. Permission refusals from the store are `FORBIDDEN`, missing records `NOT_FOUND`, as the store tells them apart, except that a refusal about one record the user may not read is answered as a missing record (see "Decisions").
- **Reads** run in a `REPEATABLE READ, READ ONLY` transaction, so the store's queries share one snapshot.
- **A record's history** (`src/records/history.rs`) is `erpcraft_audit::history` behind the record gate, in one read-only transaction: a name is turned into the id through the record store (`read`), then erpcraft-audit checks read on the record (`erpcraft_permissions::authorize`) and reads one page of its rows by id, newest first. The cursor is the last row's id; when a page is full, one more row is looked for, so `has_more` is exact. Each row carries its id, the record's name then, the operation, the actor (`user` with an id, or `system` with a name), the time in ISO 8601 and the audit log's `changes` as stored (sensitive fields are never in it; personal ones are named without values).
- **Writes** need an `idempotency-key` header (1 to 128 bytes of visible ASCII), or are refused with `IDEMPOTENCY_KEY_REQUIRED`. Each runs in one transaction whose first statement is `SET TRANSACTION ISOLATION LEVEL SERIALIZABLE`: claim the key (insert its row with the SHA-256 of method, path and query, and body, per tenant and user), make the change through the store (which checks permissions and writes the audit row on the same connection), store the response (status, `data`, `Location`) on the key's row, commit. A retry with the same key and request gets the stored response, marked `idempotency-replayed: true`, with nothing run again; the same key with another request is `IDEMPOTENCY_KEY_REUSED`. Two requests with one key at once: the second waits on the first's row, then fails its serializable insert, and its retry replays. A serialization failure or deadlock, from the store or from the commit, runs the whole transaction again: 5 attempts in all, waiting 10, 20, 40 and 80 ms plus up to as much again of random jitter (`RetryPolicy`), then `UNAVAILABLE`.
- **Rate limits** are counters in Postgres (`api_rate_limits`), one per bucket and fixed one-minute window, stepped by one `INSERT ... ON CONFLICT ... DO UPDATE SET hits = hits + 1 RETURNING` outside any write's transaction, so refused and rolled-back requests count. 60 a minute per client address for the sign-in routes and for requests with refused credentials, 600 per principal, 30 writes per principal (the defaults in `src/config/limits.rs`; `Config::rate_limits` overrides them). Over the limit is `RATE_LIMITED` with `Retry-After`. Every gated response carries `X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset` (seconds until the window ends) of its tightest bucket. erpcraft-auth's own sign-in limits (per account, per address) apply too. The client address, for the address limit and for erpcraft-auth's, is `ClientAddress` (`src/edge/client_address.rs`): the connection's peer, unless the peer is a trusted proxy (`Config::trusted_proxies`, empty by default). Then `X-Forwarded-For` is read from the right, stepping over trusted addresses, and the first address that is not trusted is the client; entries left of it are never read, so a forged left-most entry changes nothing. If every entry is trusted, the left-most is the client. Anything malformed in the part read (an entry that is not a bare IP address, an empty entry, more than 32 entries) falls back to the peer, as does a trusted peer that sent no header.
- **The clean-up job** (`src/cleanup/`), a background task started with the app state, deletes idempotency keys that expired more than 10 minutes ago (a grace period no write's transaction outlasts, so a retry that began before its key expired never finds it deleted and does the write twice; the server still claims a key as new as soon as it expires) and rate-limit windows that started more than an hour ago, every 5 minutes (the first run one interval after start), as the application role, through the two functions of erpcraft-db's `20261218090000_api_cleanup_functions.sql` (the role has no `DELETE` on the tables). Each table is cleaned in batches: one function call per batch of at most 1000 rows, picked by the clean-up index (`ORDER BY ... LIMIT`) and deleted by primary key, until a batch comes back short or 100 batches have run, so no statement holds many row locks for long and a backlog is worked off over several runs. A key a new request takes over between the pick and the delete is kept (the delete checks `expires_at` again on the row it locks). A failed run is logged and the next comes an interval later; the job never panics, and ends when `AppState::stop_cleanup` is called, when the state is dropped, or when the pool closes. A stop during a run lets the statement in progress finish and starts no other, the second table's first included: the run asks before every statement after its first. `run_cleanup(pool, &CleanupConfig)` runs one clean-up at once and returns a `CleanupReport` (keys and windows deleted), for an embedding application's own scheduler and for tests; the job runs the same on its interval. Every server runs its own; two at once never delete a row wrongly.
- **Security headers** on every response: `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `X-Frame-Options: DENY`.
- **The change feed** (`src/changes/`) is described in its own section below.
- **Limits on everything:** the request timeout (30 s; the request's work is dropped, and whether a write was kept is unknown, since the timeout may fire while `COMMIT`'s reply is awaited: the caller retries it with the same idempotency key, which is safe because the change and its stored response commit together), the body limit (1 MiB, `PAYLOAD_TOO_LARGE`), the pool's acquire timeout (5 s), Postgres's `statement_timeout` (20 s) and `idle_in_transaction_session_timeout` (60 s).

## Routes

| Method and path | What it does |
|---|---|
| `GET /api/v1/<plural>` | List, `?cursor=…&limit=…` (20 by default, 1 to 100), in id order; `meta.cursor` and `meta.has_more` |
| `POST /api/v1/<plural>` | Create; `201` with `Location` naming the by-name path |
| `GET`, `PUT`, `PATCH`, `DELETE /api/v1/<plural>/{name}` | Read, replace, update, delete one record by name; delete answers `204` with no body |
| `GET`, `PUT`, `PATCH`, `DELETE /api/v1/<plural>/by-id/{id}` | The same, by numeric id |
| `GET`, `PUT /api/v1/<single>` | A single record type's one record (`/api/v1/tenant-settings`) |
| `GET /api/v1/<plural>/{name}/history`, `GET /api/v1/<plural>/by-id/{id}/history` | The record's history: its audit rows (`erpcraft_api::HistoryEntry`), newest first, `?cursor=…&limit=…` (20 by default, 1 to 100); `meta.cursor` and `meta.has_more` |
| `GET /api/v1/changes` | The change feed's WebSocket (`erpcraft_api::CHANGES_PATH`); see "Change feed" |
| `POST /api/v1/auth/sign-in` | `SignInRequest` (the tenant by name) gives a `SessionResponse` |
| `POST /api/v1/auth/refresh` | `RefreshRequest`, with `x-tenant`, gives a new pair |
| `POST /api/v1/auth/sign-out` | The bearer token (access or refresh) with `x-tenant`; revokes the session; `204` |
| `POST /api/v1/users` | Create a user through erpcraft-auth (`NewUserRequest`: email, full name, language, time zone, user type, and an optional first password); `201` with `Location` and the user as `GET /api/v1/users/{name}` reads them; needs Create on User; see "User administration" |
| `PUT /api/v1/users/{name}/password` | Set a user's password (`PasswordRequest`); revokes their sessions; `204`; the user themself, or Write on that user |
| `POST /api/v1/users/{name}/disable` | Disable a user; revokes their sessions; `204`, again `204` for a disabled user; needs Write on that user |
| `GET /healthz` | The process is up; never touches the database |
| `GET /readyz` | `SELECT` within 2 s of the newest applied migration, at least the newest this binary embeds; `503 UNAVAILABLE` otherwise |

The generic `POST /api/v1/users` is not mounted (the user route takes its place), and the generic `PUT` and `PATCH` of a user are refused by the record store (`NOT_ALLOWED_HERE` as 405): users are written through erpcraft-auth. The sign-in routes need no idempotency key (each issues new tokens; signing out twice changes nothing). Health and readiness need no credentials and are not rate-limited. Times are ISO 8601 in UTC to the second (`2026-01-15T09:30:00Z`), made with jiff from erpcraft-auth's microsecond timestamps, the fraction cut off.

## User administration

Users are created, given passwords and disabled through erpcraft-auth, which normalises and checks the email (it is also the user's name), the language and the time zone, holds the password policy and the argon2id hashes, and signs a disabled user out everywhere. The record store refuses the generic create, replace and update of users for that reason; reading, listing and deleting users stay with the record routes. The routes live in `src/users/`, at the paths the route table gives the User record type, behind the record gate (authentication, the principal's limit and its write limit).

- **Every route is a write, run as the record writes are**: an idempotency key, one `SERIALIZABLE` transaction that claims it, checks the caller's permission, calls erpcraft-auth's `create_user_on`, `set_password_on` or `disable_user_on` on the same connection, reads the user back through the record store, writes the audit row, stores the response under the key and commits; retried on a serialization failure, replayed on a retry with the same key.
- **Permissions are the record store's**, asked through `erpcraft_permissions::authorize` before erpcraft-auth is called: Create on User to create; Write on that user's record to disable or to set someone else's password; a user may always set their own. A user the caller may not read is answered on the two `{name}` routes exactly as a missing one (404); one they may read but not write is 403. A create is read back as the caller, so a caller with Create but not Read on users is refused (403) and the create rolls back.
- **Passwords are never stored but as erpcraft-auth's argon2id hash.** A password is checked against the policy (422 naming `password`) and hashed before the transaction. Request hashes leave it out: a create's covers its fields with only whether a password was given, a password set's covers the method and the path; a request hash is a fast, unsalted SHA-256 the application role can read, so a password in it could be found by guessing. The stored responses are the user as read (no password field exists) and an empty `204`. So a retry with the same key replays the first answer even with another password, as for any retry. Setting a password changes no field of the User record and leaves no audit row.
- **Setting a password and disabling revoke every session of the user** (erpcraft-auth does both): their access and refresh tokens stop working at once. API keys survive a password change, and are refused while their user is disabled.
- **Disabling is an action** (`POST .../disable`), not a field write: erpcraft-auth offers no general profile update yet, and the server never writes user rows itself. Disabling a disabled user answers `204` and writes no audit row (no field changed).
- **Refusals from erpcraft-auth** are `VALIDATION_FAILED` (422) with `details` naming the field (`email`, `full_name`, `language`, `time_zone`, `password`), and `CONFLICT` (409) for an email another user of the tenant has.

## Change feed

A WebSocket at `/api/v1/changes` (#14). The client and server speak `erpcraft_api`'s `ClientMessage` and `ServerMessage` (`crates/erpcraft-api/src/changes.rs`), one JSON object per text frame. An event says which record changed, how, which fields (names only) and when; the client reads the record through the API.

- **The source is the audit log.** Every write through the API already inserts an `audit_log` row in its own transaction; the feed only reads those rows, so it adds no write path and a change is in the feed exactly when it committed.
- **Order that misses nothing.** `audit_log.id` is handed out at insert, not at commit, so "everything after id N" could skip a row whose transaction committed late. The migration `20261217090000_change_feed.sql` adds `txid` (the inserting transaction's id, set by the database) and an index on `(txid, id)`. A row is released only when `txid < pg_snapshot_xmin(pg_current_snapshot())`, that is, once every transaction that could still insert an earlier row has ended, and rows are read in `(txid, id)` order. A position in the feed is that pair; the cursor a client keeps is its text, `"<txid>.<id>"`, parsed strictly.
- **One reader per process** (`src/changes/reader.rs`), started with the app state: it listens on `erpcraft_changes` (a statement trigger notifies at commit) through a connection of its own (a pool of one beside the application's, never one of the requests' connections), reads the released rows after its position for every tenant, 500 at a time, and hands each to every connection of the process through a broadcast channel. It also reads every 5 s in case a notification was lost, and every 250 ms while rows are held back by an older transaction still running. A lost listening connection is opened again with a growing wait (250 ms doubling to 30 s), and the log is read at once. Every process reads the same table, so a change made through any process reaches users on every process.
- **Auth is the first message.** A browser's WebSocket can't set headers, so the route has no bearer gate; it sits behind the address rate limit like the sign-in routes. The first frame must be `auth` (tenant and token), within 10 s; it is checked by the same code as a bearer request (`auth::authenticate_token`). Success answers `ready`; anything else answers `error` (`UNAUTHENTICATED`, no subscription) and the connection closes. A principal may hold 8 connections; one more is refused `RATE_LIMITED` and closed.
- **Token expiry.** The token is checked again before a subscription is accepted, before a catch-up and before each event (live or replayed), when its last check is more than 30 s old (the server learns no expiry from erpcraft-auth, and this also catches revoked keys and disabled users). A refused token answers `error` (`UNAUTHENTICATED`) once, and a `subscribe` meanwhile is refused `UNAUTHENTICATED` naming it; a catch-up cut short keeps its cursor where it got to. Nothing is sent until an `auth` for the same tenant and user arrives, after which every subscription is caught up from its own cursor, so nothing is missed. An `auth` for another user or tenant is refused (`BAD_REQUEST`) and the connection closed.
- **Subscriptions.** `subscribe` names a record type or one record by its route path (`companies`), resolved from `erpcraft_meta::routes` as the record routes are. An unknown path is `NOT_FOUND`; a duplicate id, more than 64 subscriptions, a malformed cursor, or one record of a single record type (which has no id) is `BAD_REQUEST`. Watching a record type needs read on the type, as a list does (`FORBIDDEN` otherwise); watching one record needs read on that record, and a refusal reads exactly like a missing record (`NOT_FOUND`, "No such record."). The answer is `subscribed` with `after`, or the feed's current position. With `after`, the released events after it are sent first, from the audit log, then live events, with no gap and none twice; more than 1000, or an `after` beyond the feed, answers `reset` with the current position instead.
- **Permission at send time.** Each event is checked once per connection (not per subscription) against the user's permissions now, on a pooled connection: read on that record (`erpcraft_permissions::authorize`), or for a single record type a read through the record store. Refused or missing: nothing is sent. A delete can't be checked against a record that is gone, so it is sent only to users who may read every record of the type, with no user permission or owner rule narrowing it (`ListFilter::is_whole_tenant`).
- **Fields** are the names in the audit row's `changes`: the record's own fields and each table field whose rows changed, sorted, without repeats, never a value; none for a create or a delete. Sensitive fields never reach the audit log, so never the feed. `at` is the row's `recorded_at` (the writing transaction's start) in ISO 8601 UTC to the second.
- **No gaps, no repeats.** Each subscription keeps the last position it dealt with and is never sent a row at or before it. A connection takes its receiver before it reads the feed's position, and the reader publishes a position before it sends the row, so a subscription from the current position misses nothing after it. A connection whose receiver fell behind (1024 rows kept) catches each subscription up from the audit log. A check or read that fails ends the subscriptions it was for with an `error` naming each (`UNAVAILABLE` or `INTERNAL`); the client subscribes again from its last cursor. A subscription without `after` starts at the feed's released position, which can be a moment behind the newest commit (a row waits until every older transaction has ended), so it may be sent a change committed just before it subscribed; it never misses one made after `subscribed`.
- **Limits and hygiene.** Text frames only, 16 KiB each (the library refuses over twice that outright): a larger or binary frame is answered with an error and the connection closed. A text frame that is not a message is `BAD_REQUEST` (before `auth`: refused and closed). Pings are answered by the library; the server pings every 30 s and closes a connection silent for two intervals. Each connection's outgoing queue holds 256 messages; a client that lets it fill is closed. On shutdown every connection gets a close frame ("going away"), also one opened as shutdown began and one whose handler is waiting on the database (the handler is dropped where it waits), and new ones are refused; the binary waits up to 10 s for them to close. Logs carry the upgrade's request id, never a token.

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
| `ERPCRAFT_FEED_POLL_MS` | `5000` | How long the change feed's reader waits for a notification before it reads the audit log anyway |
| `ERPCRAFT_FEED_HELD_BACK_POLL_MS` | `250` | How soon it reads again while rows are held back by an older transaction still running |
| `ERPCRAFT_FEED_AUTH_TIMEOUT_SECS` | `10` | How long a new change-feed connection has to send its `auth` message |
| `ERPCRAFT_FEED_CATCH_UP_LIMIT` | `1000` | The most events one subscription is caught up with from the audit log before it gets a `reset` |
| `ERPCRAFT_FEED_MAX_FRAME_BYTES` | `16384` | The largest frame a change-feed client may send |
| `ERPCRAFT_FEED_CONNECTIONS_PER_USER` | `8` | Change-feed connections one user of one tenant may hold at once |
| `ERPCRAFT_TRUSTED_PROXIES` | none | Comma-separated addresses or CIDR ranges (`10.0.0.0/8, 2001:db8::/32`) of reverse proxies whose `X-Forwarded-For` names the client; proxies only, never a range that also holds clients |
| `ERPCRAFT_CLEANUP_INTERVAL_SECS` | `300` | How long the clean-up job waits between runs |
| `ERPCRAFT_CLEANUP_BATCH_SIZE` | `1000` | The most rows one clean-up statement deletes; at most 10,000 are used (`MAX_CLEANUP_BATCH_SIZE`, the cap the database functions apply too) |

The change feed's other limits (outgoing queue 256, rows kept for slow connections 1024, token recheck 30 s, ping 30 s) are `FeedConfig` fields with those defaults. `ERPCRAFT_TRUSTED_PROXIES` is read by `TrustedProxies::read_env`, and the `ERPCRAFT_CLEANUP_*` variables by `CleanupConfig::read_env`, as the feed's are by `FeedConfig::read_env`; the clean-up's other limits (100 batches per table per run, rate-limit windows kept an hour) are `CleanupConfig` fields. A retention shorter than a window (60 s) plus a 10-minute grace period, 660 s in all, is raised to that (`CleanupConfig::effective_rate_limit_retention`, `MIN_RATE_LIMIT_RETENTION`), and the database function applies the same floor, so no setting deletes a window a request may still be counting in (a counting statement picks its window when it starts and may reach the row up to a statement timeout later; a deleted window would be recreated with a count of one). The binary (`src/main.rs`) calls both `read_env` functions at start and `AppState::stop_cleanup` on shutdown. The reader listens through one more connection of its own, outside the pool: a server opens at most `ERPCRAFT_DATABASE_MAX_CONNECTIONS` plus one, which counts against Postgres' `max_connections`.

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
| `src/app/state.rs` | `AppState` (pool, sign-in service, record store, route table, config, change feed, clean-up job) and `StartError` |
| `src/app/router.rs` | `app`: the routes, the gates and the layers |
| `src/config/mod.rs` | Re-exports the configuration |
| `src/config/limits.rs` | `RateLimits`, `RetryPolicy` and their defaults |
| `src/config/settings.rs` | `Config`, `PoolSettings` and their defaults |
| `src/config/env.rs` | `Settings` from the environment, `SettingsError` |
| `src/edge/mod.rs` | Re-exports the edge layer |
| `src/edge/layer.rs` | The edge layer: request id, timeout, envelopes for bare responses, response headers; the panic response |
| `src/edge/client_address.rs` | `ClientAddress` and `client_address`: the peer, or behind a trusted proxy the address `X-Forwarded-For` names |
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
| `src/records/table.rs` | `RouteTable` and `RouteTarget`, and the history path of each record path by name or by id |
| `src/records/mount.rs` | One method router per path, one handler per operation |
| `src/records/context.rs` | `RecordContext`: what every record handler starts from |
| `src/records/read.rs` | List and read |
| `src/records/history.rs` | A record's history: the page of its audit rows, the cursor, the rows on the wire |
| `src/records/write.rs` | Create, replace, update and delete: the idempotent, retried transaction |
| `src/records/refusal.rs` | A refused write: answered as a missing record when the user may not read it, asked in the write's transaction |
| `src/records/location.rs` | The `Location` of a created record |
| `src/users/mod.rs` | Declares the user administration files and re-exports its routes and `is_replaced` |
| `src/users/paths.rs` | `UserPaths` from the route table, and the generic operation the user routes replace (`is_replaced`) |
| `src/users/routes.rs` | `user_routes`: the three routes on their paths |
| `src/users/context.rs` | `UserContext`: what every user route starts from, and the user name a path gives |
| `src/users/write.rs` | The idempotent, retried transaction of a user write, `Plan` and `Change` |
| `src/users/access.rs` | Create on User, and the user a `{name}` route names found for a write (themself, or Write; hidden when unreadable) |
| `src/users/stored.rs` | A user read back through the record store, and the audit rows of a create and a disable |
| `src/users/create.rs` | `POST /api/v1/users`: the body, its fingerprint for the request hash, the create through erpcraft-auth |
| `src/users/password.rs` | `PUT /api/v1/users/{name}/password`: the password hashed first, set through erpcraft-auth |
| `src/users/disable.rs` | `POST /api/v1/users/{name}/disable`: the disable through erpcraft-auth and its audit row |
| `src/changes/mod.rs` | Declares the change feed's files and re-exports the feed and its route |
| `src/changes/socket.rs` | The WebSocket route, the upgrade, one task per connection, the writer, pings and frame handling |
| `src/changes/session.rs` | `Session`: one connection's state, its messages, `auth` first, admission, token rechecks and lapses |
| `src/changes/subscribe.rs` | Starting a subscription: its checks, the permission to watch, `subscribed` |
| `src/changes/deliver.rs` | Sending live events and catching subscriptions up from the audit log, with `reset` |
| `src/changes/access.rs` | The feed's permission checks: may subscribe, may see this event now |
| `src/changes/protocol.rs` | Reading frames, the bounded outgoing queue, close codes and the errors a client is told |
| `src/changes/hub.rs` | `ChangeFeed`: the reader's channels, the feed's position, connections per principal, shutdown |
| `src/changes/reader.rs` | The reader task: listening, polling, reading released rows in pages, reconnecting with backoff |
| `src/changes/source.rs` | The feed's queries of the audit log: the newest released position, released rows after a position, any rows after one |
| `src/changes/row.rs` | `FeedRow`: an audit row as the feed sends it, the changed field names, the time in ISO 8601 |
| `src/changes/cursor.rs` | `Position` and its strict cursor text, `"<txid>.<id>"` |
| `src/changes/targets.rs` | `FeedRoutes` (route paths to record types and back) and `Watch` (what a subscription matches) |
| `src/changes/error.rs` | `FeedError`, and what a client is told for each |
| `src/config/proxies.rs` | `TrustedProxies` and `IpRange` (addresses and CIDR ranges, parsed by hand), and `ERPCRAFT_TRUSTED_PROXIES` |
| `src/config/cleanup.rs` | `CleanupConfig`: the clean-up job's interval, batch size, batches per run and rate-limit retention, and its `ERPCRAFT_CLEANUP_*` variables |
| `src/cleanup/mod.rs` | Declares the clean-up job's files and re-exports the job and `run_cleanup` |
| `src/cleanup/job.rs` | `CleanupJob`: the background task, its schedule (tested on Tokio's paused clock with a stand-in run), stopping and its logging |
| `src/cleanup/sweep.rs` | One run: the order of its batched deletes (stopping between statements), `run_cleanup`, `CleanupReport`, `CleanupError` |
| `src/config/feed.rs` | `FeedConfig`: the change feed's timings and limits, and its `ERPCRAFT_FEED_*` variables |
| `src/health/mod.rs` | Re-exports the health routes |
| `src/health/handlers.rs` | `/healthz` and `/readyz` |
| `tests/common/mod.rs` | The fixture: a migrated database (erpcraft-db's helper, included unchanged), the app as the application role, users with roles and API keys, requests through the router in-process |
| `tests/records_api.rs` | Every operation end to end on Company, Currency and Tenant Settings, a refused request for each kind of default rule, and refused writes answered as missing records (no read) or 403 (read allowed) |
| `tests/writes_api.rs` | Idempotency: no key, a replayed retry, a reused key, concurrent requests (sent together, and a second held waiting on the first's uncommitted key by a table lock, which then replays), a failed write, a replayed delete, keys per user |
| `tests/auth_api.rs` | Sign-in, refresh, sign-out and their refusals |
| `tests/changes_api.rs` | The change feed over a real socket: create, change and delete events; refused subscriptions and a lost permission; a reconnect that gets exactly what it missed; a late-committing older transaction; refused sign-ins and frames; another tenant's changes |
| `tests/client_feed.rs` | `erpcraft-client` against this server over a real socket: sign-in, record calls and the change feed together (a subscription goes live, sees a create, a change and a delete; a record subscription gets only its record; a refused subscription) |
| `tests/history_api.rs` | A record's history: a created and changed record's rows by name and by id, paging and `has_more`, bad cursors and limits, and a record the user may not read answered as missing |
| `tests/cleanup_job.rs` | `run_cleanup` called directly as the application role, with no timer: expired keys (more than one batch of them, and no more batches than a run may have) and old windows go, a live key, a key expired 5 minutes ago (within the grace period) and a recent window stay; the role can't `DELETE` from the two tables, and the window function keeps a window still counting even when given no retention |
| `tests/users_api.rs` | User administration: a create answered as read with its `Location` that signs in with its password, a bad email, a taken email, a caller without Create, one's own password and someone else's without the right, disabling (sessions revoked, twice is `204`), a replayed create, and no password in a response, the audit log or the idempotency table |
| `tests/edge_api.rs` | Envelopes and request ids for each error class, security headers, rate limits, the client address behind a trusted proxy (and with none), health and readiness |

## Running the tests

The Postgres tests are built only with the `postgres-tests` feature and need `ERPCRAFT_TEST_DATABASE_URL`, as erpcraft-db's do (each test makes, migrates and drops its own database):

```sh
ERPCRAFT_TEST_DATABASE_URL=postgres://postgres@localhost:55432/postgres cargo test -p erpcraft-server --features postgres-tests
```

## Decisions

- **A failed write's response is not stored.** The key's claim, the change and the response commit together, so any failure rolls back the claim too: nothing was applied, and a retry runs again (a corrected request may take the key). Only successful responses are replayed. A key never stands claimed without a response, so nothing blocks a retry.
- **Keys expire after 24 hours** (`Config::idempotency_lifetime`); an expired key is taken over by the next request, and the clean-up job deletes it (and counters an hour old) later.
- **The clean-up runs in the server, as the application role**, not as a separate job acting as the owner: every deployment then cleans up without another process to schedule, and the role gets no `DELETE` at all, only `EXECUTE` on two `SECURITY DEFINER` functions that delete expired keys and windows older than the retention (never younger than a window plus a 10-minute grace period, whatever they are passed). So a bug or a stolen connection can't reset clients' rate limits: a window's `window_start` can't be changed, and only windows past the floor can be deleted. Keys are protected less: the role may move a key's `expires_at` (it must, to take over an expired key), and a key moved into the past is treated as expired by the server at once and, if moved more than the 10-minute grace into the past, can be deleted through the function at once (the function compares the stored time, not when it was written), so a stolen connection can still make the server forget a key whose write may be retried; what the functions prevent is deleting live keys in bulk without touching them first. It runs in every server process; the batches make concurrent runs cheap (they wait on each other's row locks for one batch at most and find the rows gone).
- **A replay carries its own request id** in the header and in `meta`, and the stored `data`, status and `Location`.
- **The tenant is named in a header**, because erpcraft-auth finds tokens within a tenant (its README, "Decisions"). Header values are visible ASCII, so a tenant name outside ASCII can't be sent yet.
- **An unknown tenant at sign-in reads as invalid credentials**; it skips the password hash, so it answers faster than a wrong password (no attempt can be recorded for a tenant that does not exist).
- **The client address is the connection's peer unless the peer is a trusted proxy.** Only then is `X-Forwarded-For` read, from the right (the end proxies append to), past trusted addresses: the first untrusted entry is the last hop a trusted proxy saw, and nothing further left can be told apart from what a client wrote. A malformed entry in that part falls back to the peer rather than guessing. The list must name proxies only: an ordinary client whose address falls inside a trusted range is skipped like a proxy, and an entry further left, which that client may have written, is then taken. Trust the proxies' own addresses or a range reserved for them, never a range clients share. The CIDR parser is our own (`src/config/proxies.rs`, `addr` or `addr/prefix` over the standard library's address types): `ipnet` is in the dependency tree, but using it directly would add a dependency for some twenty lines. IPv4 ranges are written in IPv4; an IPv4-mapped IPv6 peer is compared as IPv4. The standard `Forwarded` header (RFC 7239) is not read.
- **The rate-limit window follows the database's clock**, so servers with drifting clocks count alike; `X-RateLimit-Reset` is in seconds from now.
- **Readiness reads `_sqlx_migrations`** (the migration grants the application role `SELECT` on it), so a server ahead of its database stays out of rotation.
- A lock reported by erpcraft-auth's sign-in becomes `RATE_LIMITED` with `Retry-After` measured from the clock the sign-in service reads (`AppState::with_clock` hands both the same one; `AppState::new` uses the system clock), so a test's fake clock and the header agree.
- **A record the user may not read reads as missing.** A read of one record (by name, by id, or a single record type's) that the permission check refuses is answered exactly as a record that does not exist: 404 `NOT_FOUND`, "No such record.", so a refusal never tells the client the record is there. The refusal goes to the log only, at debug level with the request id like every other 4xx. A refused list and a refused create stay 403 `FORBIDDEN`: neither names one record.
- **A write to a record the user may not read reads as missing too.** A replace, update or delete the store refuses is answered 404 `NOT_FOUND`, "No such record.", exactly as the same write to a record that does not exist, when the user may not read the record either; when they may read it, the refusal stays 403 `FORBIDDEN` (they already know it exists). Whether they may read is asked by reading the record through the store on the write's own connection, in its transaction (`src/records/refusal.rs`): the same snapshot as the refused write, so nothing can change between the two answers, and the extra read runs only on the refusal path. A read that fails for another reason is answered as that failure (a lost serialization race retries the write).
- **The change feed reads the audit log**, released below the snapshot's `xmin` and ordered by `(txid, id)`, rather than adding a second write path or an "id after N" cursor that could skip a late commit. A long transaction anywhere in the cluster holds the feed back (delays it, never loses a change); the server's own transactions are bounded by `idle_in_transaction_session_timeout`.
- **A deleted record's event goes only to users who read every record of its type unrestricted.** The record is gone, so the user's permissions can't be checked against it; a user restricted by user permissions (or reading only their own records) does not see deletes.
- **The feed's token is checked again lazily**, before a subscription, a catch-up or an event, when its last check is more than 30 s old, rather than on a timer: an idle connection costs no queries, and nothing is sent on a token that was refused.
- **The feed listens through a connection outside the pool**, a pool of one built from the application pool's connect options (same server, database, login user and settings; no role switch, which `LISTEN` does not need). Held for good, a pooled listener took one of the requests' connections, and with `ERPCRAFT_DATABASE_MAX_CONNECTIONS=1` the only one, so requests and the feed's own reads timed out. Polling only when the pool has one connection was the other choice; it was not taken because it makes every change wait up to the fallback poll (5 s) in that configuration and still costs a pool of two half its connections. The price is one connection beyond the configured size, said in "Configuration".
- **A handler is dropped where it waits when shutdown begins.** That leaves no session half-updated that matters: the session is dropped right after, and at every await a subscription's cursor names only what was already queued for the client (a cursor moves in the same step that queues its event or reset).
- **An `auth` for another user on an open connection is `BAD_REQUEST` and closes the connection**, not `UNAUTHENTICATED`, which tells a client to send its token again.
- **A record's history reads as the record does.** Its history is shown to exactly the users who may read the record (erpcraft-audit asks the same permission check), and a refusal is answered as a missing record (404 `NOT_FOUND`, "No such record."), as a read is. The values in `changes` are the ones a reader of the record already sees: the record store has no field-level read rules yet (`permlevel`), and when it gets them the history must hide the same fields.
- **Replays do not check permissions again.** A replay returns the stored response even if the user has lost read access since the write. It stays that way: a replay is only for the same tenant and user, with a byte-identical request, within the key's 24-hour life, and it hands back what that user was already sent.
- **User administration goes through erpcraft-auth, on the server's transaction.** erpcraft-auth's user writes each ran their own transaction, so the server could not claim an idempotency key and audit in the same one; erpcraft-auth now has `_on` variants that take the caller's connection, and its own methods call them. The generic create of users is left out of the route table (`src/users/paths.rs`, read by `RouteTable::build`) so the user route can take `POST` on the same path; replace and update stay mounted and refused by the record store, which says why.

## Not yet

- CORS: the browser UI decides its origins; the browser test of the client settles the headers (issue #48).
- A test that connects to Postgres over TLS: `sslmode=require` and `verify-full` build but nothing connects that way yet (issue #47).
- Deleting a record through the API can leave its attachments' content queued for erpcraft-files' sweep, and nothing in this server runs the sweep: the sweeper needs a consumer (issue #45).
- Background jobs beyond the clean-up (the attachment sweep above).
- The history of a single record type's record (its audit rows are keyed by the tenant, and erpcraft-audit checks read on a record id), and of a deleted record (erpcraft-audit refuses it as missing).
- Change feed: filters on a record type's subscription (the list API has none yet), a user's own notifications (no notification record type exists yet), and submit and cancel beyond passing the audit log's operation through. Users restricted by user permissions do not see deletes (see Decisions). A catch-up checks each row's permission on its own (up to the catch-up limit per subscription), and reads past other tenants' rows in the audit log's order.
- Tenant names outside ASCII in `x-tenant`.
