-- SPDX-License-Identifier: AGPL-3.0-only
-- The HTTP API's own state (#13), kept in Postgres so the server holds none between requests
-- (`docs/plan.md`, "Deployment and high availability"): any server can answer any request, and
-- a retry may land on another server than the first attempt. Written new; neither table is a
-- record type (no name, no routes, no permission rules), so `tests/schema_drift.rs`, which
-- compares only the generated tables, leaves them out.
--
-- `api_idempotency_keys`: one row per write's idempotency key, per tenant and user.
--
-- - erpcraft-server claims the key (INSERT) as the first statement of the write's SERIALIZABLE
--   transaction, makes the change, then sets the response columns and commits, all at once. So
--   a committed row always has its response; the response columns are nullable only because
--   they are filled later in the same transaction. A second request with the key waits on the
--   first's row through the primary key, then replays the stored response (the same request)
--   or is refused (another request: `request_hash` differs). A failed write rolls back its claim
--   with it, so a failure leaves no row and is not replayed.
-- - `request_hash`: SHA-256 of the method, the path and query, and the body, with a zero byte
--   between each.
-- - `response_body`: the response envelope's `data` as JSON text, kept as text so a replay sends
--   back exactly what was sent; NULL for `204 No Content`. `response_location`: a create's
--   `Location`.
-- - `expires_at`: after it, the key is free again; erpcraft-server takes an expired row over in
--   its INSERT (`ON CONFLICT ... DO UPDATE ... WHERE expires_at <= now()`). Clean-up, by a job
--   acting as the owner (not written yet; the index is in place):
--     DELETE FROM api_idempotency_keys WHERE expires_at <= now();
-- - The row goes with its user (ON DELETE CASCADE, run as the table's owner).
--
-- `api_rate_limits`: one counter per bucket and fixed one-minute window.
--
-- - `bucket`: `address:<ip>` (requests without valid credentials), `principal:<tenant>:<user>`
--   (every request of a user) or `write:<tenant>:<user>` (their writes). No foreign key: an
--   address belongs to no tenant, and a counter lives a minute; a tenant or user deleted
--   meanwhile leaves a counter that the clean-up removes.
-- - erpcraft-server steps it with one statement outside any transaction of its own:
--   `INSERT ... ON CONFLICT (bucket, window_start) DO UPDATE SET hits = hits + 1 RETURNING`, so
--   concurrent servers count each request exactly once, refused and rolled-back ones included.
--   The window follows the database's clock.
-- - Clean-up, by a job acting as the owner (not written yet; the index is in place):
--     DELETE FROM api_rate_limits WHERE window_start < now() - interval '1 hour';
--
-- Grants: the application role may read both tables, insert rows, and update only what
-- erpcraft-server changes; it never deletes. It may also read sqlx's `_sqlx_migrations`, so
-- the readiness check can tell whether the database holds every migration the binary embeds.
-- Tables are created as `erpcraft_owner`, like everything else
-- (`20261210100000_ledger_roles.sql`); the grant on `_sqlx_migrations` comes first, from the
-- migration runner, who created that table and owns it.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);

GRANT SELECT ON _sqlx_migrations TO erpcraft_app;

SET LOCAL ROLE erpcraft_owner;

CREATE TABLE api_idempotency_keys (
    tenant_id         bigint       NOT NULL,
    user_id           bigint       NOT NULL,
    idempotency_key   varchar(128) NOT NULL,
    request_hash      bytea        NOT NULL,
    created_at        timestamptz  NOT NULL,
    expires_at        timestamptz  NOT NULL,
    response_status   smallint,
    response_body     text,
    response_location text,
    PRIMARY KEY (tenant_id, user_id, idempotency_key),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT api_idempotency_keys_key_visible_ascii CHECK (idempotency_key ~ '^[!-~]+$'),
    CONSTRAINT api_idempotency_keys_hash_sha256 CHECK (length(request_hash) = 32),
    CONSTRAINT api_idempotency_keys_expiry_after_creation CHECK (expires_at > created_at),
    CONSTRAINT api_idempotency_keys_success_status
        CHECK (response_status BETWEEN 200 AND 299)
);

-- The clean-up of expired keys.
CREATE INDEX api_idempotency_keys_expiry ON api_idempotency_keys (expires_at);

CREATE TABLE api_rate_limits (
    bucket       varchar(128) NOT NULL,
    window_start timestamptz  NOT NULL,
    hits         bigint       NOT NULL,
    PRIMARY KEY (bucket, window_start),
    CONSTRAINT api_rate_limits_bucket_shape
        CHECK (bucket ~ '^(address:[0-9A-Fa-f:.]+|(principal|write):[0-9]+:[0-9]+)$'),
    CONSTRAINT api_rate_limits_hits_positive CHECK (hits > 0)
);

-- The clean-up of old windows.
CREATE INDEX api_rate_limits_window ON api_rate_limits (window_start);

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON api_idempotency_keys, api_rate_limits FROM erpcraft_app, PUBLIC;

GRANT SELECT ON api_idempotency_keys TO erpcraft_app;
GRANT INSERT (tenant_id, user_id, idempotency_key, request_hash, created_at, expires_at)
    ON api_idempotency_keys TO erpcraft_app;
GRANT UPDATE (request_hash, created_at, expires_at, response_status, response_body,
              response_location)
    ON api_idempotency_keys TO erpcraft_app;

GRANT SELECT ON api_rate_limits TO erpcraft_app;
GRANT INSERT (bucket, window_start, hits) ON api_rate_limits TO erpcraft_app;
GRANT UPDATE (hits) ON api_rate_limits TO erpcraft_app;

RESET ROLE;
