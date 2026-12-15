-- SPDX-License-Identifier: AGPL-3.0-only
-- Agent keys (#98): the credential an AI agent signs in with at the MCP endpoint, and the trail
-- it leaves. Three things: the `agent_keys` table, the key's id in `audit_log`, and the making
-- and revoking of a key in `security_events`. Written new; none is a record type.
--
-- - `agent_keys` is shaped as `api_keys` (`20261213100000_users_and_sign_in.sql`): the SHA-256 of
--   each key (never the key), its user and label, when it was made and when it was revoked. It
--   starts with `tenant_id`, links to its user by `(tenant_id, user_id)` and goes when the user
--   is deleted. `may_write` says whether the agent may change anything: false unless the key was
--   made with writing allowed, and never changed afterwards (revoke the key and make another).
-- - Why a table of its own and not a flag on `api_keys`: everything that takes an API key today
--   looks it up in `api_keys`, so it refuses an agent key without any change, and a read-only
--   agent key cannot get round its limit by calling the ordinary API. A flag would have to be
--   checked in every one of those places, and one forgotten would let the agent write.
-- - Grants: the application role may only read `agent_keys`, to authenticate a key. Only the set-up
--   program (`erpcraft-admin`), acting as the tables' owner, makes or revokes one, so nobody who
--   reaches the application can give themself a key or turn writing on. Deleting a user takes
--   their keys with it, as the tables' owner (a cascade runs as the owner of the table).
-- - `audit_log.agent_key_id`: the agent key a user's change came through, or NULL for a change
--   that did not come through one. It stands next to `user_id`, never instead of it: an agent acts
--   as its key's user, so the row still names the user, and `audit_log_agent_key_of_user` refuses
--   the column on a system row. No foreign key, as for `user_id`: the history must outlive the
--   key (which goes with its user), and a cascade would be refused by the insert-only trigger.
--   The application role writes the column, since it writes the rows of its users' changes.
-- - `security_events` takes two more events, `agent_key_created` and `agent_key_revoked`, and
--   `agent_key_id`, the key they are about, set for exactly those events
--   (`security_events_agent_key`). `user_id` is the key's user. Both are an operator's: the row
--   names the program and the operating-system account and no acting user
--   (`security_events_agent_key_by_operator`). `security_events_actor` holds as it is: neither
--   event is `password_changed`, and no acting user is never the user. `security_events_event` is
--   replaced by the same list with the two added. The application role is not granted the new
--   column, and the events need it, so it can write neither of them.
-- - Existing rows: adding a nullable column with no default rewrites nothing, and every existing
--   row has it NULL, which each new check accepts. The checks are validated in this step: no
--   database holds real books yet. Both tables stay insert-only for everyone.
--
-- Personal data: none is added. A key's label is typed by an operator to tell keys apart (the
-- agent or the machine it is for) and is in neither log; the logs keep ids only, which lead to
-- nobody once the user is erased and their keys with them.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE agent_keys (
    tenant_id  bigint       NOT NULL,
    id         bigint       GENERATED ALWAYS AS IDENTITY,
    user_id    bigint       NOT NULL,
    label      varchar(140) NOT NULL,
    key_hash   bytea        NOT NULL,
    may_write  boolean      NOT NULL DEFAULT false,
    created_at timestamptz  NOT NULL,
    revoked_at timestamptz,
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, key_hash),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT agent_keys_sha256 CHECK (octet_length(key_hash) = 32),
    CONSTRAINT agent_keys_label_trimmed CHECK (label ~ '^\S(.*\S)?$'),
    CONSTRAINT agent_keys_revoked_after_creation CHECK (revoked_at >= created_at)
);
CREATE INDEX agent_keys_user ON agent_keys (tenant_id, user_id);

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grant below (GRANT only adds).
REVOKE ALL ON agent_keys FROM erpcraft_app, PUBLIC;
GRANT SELECT ON agent_keys TO erpcraft_app;

ALTER TABLE audit_log
    ADD COLUMN agent_key_id bigint,
    ADD CONSTRAINT audit_log_agent_key_of_user
        CHECK (agent_key_id IS NULL OR user_id IS NOT NULL);
GRANT INSERT (agent_key_id) ON audit_log TO erpcraft_app;

ALTER TABLE security_events DROP CONSTRAINT security_events_event;

ALTER TABLE security_events
    ADD COLUMN agent_key_id bigint,
    ADD CONSTRAINT security_events_event
        CHECK (event IN ('password_changed', 'password_reset', 'agent_key_created',
                         'agent_key_revoked')),
    ADD CONSTRAINT security_events_agent_key
        CHECK ((event IN ('agent_key_created', 'agent_key_revoked')) = (agent_key_id IS NOT NULL)),
    -- `os_user` stands only next to a `system_actor`, which rules out an acting user.
    ADD CONSTRAINT security_events_agent_key_by_operator
        CHECK (agent_key_id IS NULL OR os_user IS NOT NULL);

-- The application may authenticate an agent key and name it in a user's audit row; it may not
-- make, change or remove one, nor write the events that say one was made or revoked.
DO $$
BEGIN
    IF has_any_column_privilege('erpcraft_app', 'agent_keys', 'INSERT')
       OR has_any_column_privilege('erpcraft_app', 'agent_keys', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'agent_keys', 'DELETE')
       OR has_table_privilege('erpcraft_app', 'agent_keys', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change agent_keys; only the owner may';
    END IF;
    IF has_column_privilege('erpcraft_app', 'security_events', 'agent_key_id', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app may write an agent key''s event; only the owner may';
    END IF;
    IF NOT has_table_privilege('erpcraft_app', 'agent_keys', 'SELECT')
       OR NOT has_column_privilege('erpcraft_app', 'audit_log', 'agent_key_id', 'SELECT')
       OR NOT has_column_privilege('erpcraft_app', 'audit_log', 'agent_key_id', 'INSERT')
       OR NOT has_column_privilege('erpcraft_app', 'security_events', 'agent_key_id', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app lacks what authenticating and auditing an agent key needs';
    END IF;
END
$$;

RESET ROLE;
