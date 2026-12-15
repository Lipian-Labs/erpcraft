-- SPDX-License-Identifier: AGPL-3.0-only
-- Signing in through an organisation's OpenID Connect provider (#102): the provider a tenant
-- trusts, the local administrators who may always use a password, which account at the provider is
-- which user, and the short-lived rows of a sign-in under way. Written new; none is a record type.
-- A tenant with no row here signs in with passwords as before.
--
-- - `sign_in_providers`: at most one per tenant. `issuer` is the provider's issuer URL, compared
--   byte for byte; `client_id` is ERPCraft's registration there; `secret_name` is the NAME the
--   server looks the client secret up by, never the secret; `label` is what the sign-in button
--   says; `subject_claim` is the claim that names an account for good (`oid` for Microsoft Entra
--   ID, `sub` for others). `password_sign_in` says whether everybody may sign in with a password
--   (true unless turned off) or only the tenant's local administrators.
-- - `local_administrators`: who may sign in with a password while that is off.
-- - `provider_links`: one account at the provider, by `(issuer, subject)`, for one user, and one
--   per user. An email is never stored and never matches anybody by itself. A link can be inserted
--   only for the tenant's own issuer and while `provider_link_windows` holds an open window for
--   the user (`provider_links_need_open_window`): an administrator opens it, for a few days.
-- - `provider_sign_ins`: a sign-in sent to the provider, until it comes back or ten minutes pass.
--   It is found by the SHA-256 of its `state`, which is never stored. `nonce` and `code_verifier`
--   are kept as they are, because the server must present them: they are of no use without the
--   state and the client secret, and the row is deleted by the statement that reads it.
-- - `provider_sign_in_codes`: the one-time code the browser hands to the client, as its SHA-256,
--   with the client's challenge, for at most 60 seconds. Deleted by the statement that reads it.
-- - `user_sessions` learns how a session was started (`started_with`) and, for one started through
--   a provider, the time nothing can extend it past (`ends_at`, at most 12 hours after it
--   started): someone removed from the directory is out by then. A password session has no such
--   end. Existing rows are password sessions; a constant default rewrites nothing.
-- - The last local administrator. While `password_sign_in` is false, a tenant must keep at least
--   one local administrator who is enabled, has a password and has the System Manager role:
--   otherwise a provider that fails would lock everybody out. Every change that could break this
--   fires `keep_local_administrator`: turning passwords off, disabling or deleting a user, taking
--   somebody off the list, removing a password or a role row. It first updates the tenant's
--   provider row to what it already is, then looks. The update is the lock: two such changes at
--   once run one after the other, and the second sees the first; in a SERIALIZABLE or repeatable
--   read transaction (the server's writes) the second fails with a serialization failure and runs
--   again, which a lock alone would not cause. A provider cannot be removed while passwords are
--   off (`sign_in_providers_keep`). Refusals are `23514`, with a constraint name ending in
--   `_keeps_local_administrator`.
-- - The check on role rows waits for the end of the transaction, because saving a user's roles
--   deletes the rows and inserts them again. The others are immediate.
-- - `lock_sign_in_provider` gives a sign-in the tenant's issuer and password rule with the row
--   share-locked, so turning passwords off, or removing the provider, waits for a sign-in under
--   way and then revokes its session. The application role may not lock the row itself (that needs
--   UPDATE), hence the SECURITY DEFINER function. A tenant with no provider has no such row, so the
--   function share-locks the tenant's own row first, and the first provider's insert updates that
--   row (`sign_in_providers_wait_for_sign_ins`): a password sign-in that found no provider ends
--   before there is one, and turning passwords off then revokes its session. An update and not a
--   lock, for the reason given above. Removing a provider takes the provider's row alone, which a
--   sign-in under way holds.
-- - Grants: the application role reads the settings, the administrators, the windows and the
--   links. It inserts links, and inserts, reads and deletes the two short-lived kinds of row. It
--   cannot change a provider, the password rule, the administrators, a window or an existing link:
--   only the set-up program (`erpcraft-admin`), as the tables' owner, does.
-- - `security_events` takes ten more events. The five about the tenant (`provider_set`,
--   `provider_changed`, `provider_removed`, `password_sign_in_off`, `password_sign_in_on`) have no
--   user, so `user_id` may now be NULL for exactly those (`security_events_user`). Every event but
--   a password's and `provider_link_made` is an operator's (`security_events_by_operator`), and the
--   application role cannot write `os_user`, so it can forge none. `provider_link_made` is the
--   user's own act: they are its actor, as for `password_changed`. `provider_issuer` names the
--   provider for the events about one.
-- - Clean-up: the two clean-up functions there are (`20261218090000_api_cleanup_functions.sql`)
--   are for the API's own tables, and nothing removes expired sessions or tokens yet, so there is
--   none these tables belong in. erpcraft-auth deletes a tenant's expired `provider_sign_ins` and
--   codes when it writes a new one; the expiry indexes serve that and any later job.
--
-- Personal data: `provider_links.subject` is the provider's id for a person, so it is personal
-- (pseudonymous); it goes with the user, and no log ever holds it. Rows of `local_administrators`,
-- `provider_link_windows` and `provider_sign_in_codes` hold user ids and go with the user.
-- `provider_sign_ins` holds nothing about anyone (nobody is known yet). `sign_in_providers` is an
-- organisation's configuration. The two new columns of `user_sessions` say how and until when,
-- nothing about the person beyond the row they are in. `security_events` still keeps ids only;
-- `provider_issuer` names an organisation's provider, not a person.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE sign_in_providers (
    tenant_id        bigint       NOT NULL REFERENCES tenants (id),
    issuer           varchar(255) NOT NULL,
    client_id        varchar(255) NOT NULL,
    secret_name      varchar(63)  NOT NULL,
    label            varchar(60)  NOT NULL,
    subject_claim    varchar(3)   NOT NULL,
    password_sign_in boolean      NOT NULL DEFAULT true,
    PRIMARY KEY (tenant_id),
    -- https, or plain http to this machine only; no user name, query or fragment.
    CONSTRAINT sign_in_providers_issuer_url
        CHECK (issuer ~ '^https://[^\s?#@]+$'
               OR issuer ~ '^http://(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?(/[^\s?#@]*)?$'),
    CONSTRAINT sign_in_providers_client_id_visible CHECK (client_id ~ '^[!-~]+$'),
    CONSTRAINT sign_in_providers_secret_name_shape CHECK (secret_name ~ '^[a-z0-9_-]+$'),
    CONSTRAINT sign_in_providers_label_trimmed
        CHECK (label ~ '^\S(.*\S)?$' AND label !~ '[[:cntrl:]]'),
    CONSTRAINT sign_in_providers_subject_claim CHECK (subject_claim IN ('sub', 'oid'))
);

CREATE TABLE local_administrators (
    tenant_id bigint      NOT NULL,
    user_id   bigint      NOT NULL,
    added_at  timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE
);

CREATE TABLE provider_links (
    tenant_id bigint       NOT NULL,
    user_id   bigint       NOT NULL,
    issuer    varchar(255) NOT NULL,
    subject   varchar(255) NOT NULL,
    linked_at timestamptz  NOT NULL,
    PRIMARY KEY (tenant_id, user_id),
    UNIQUE (tenant_id, issuer, subject),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT provider_links_subject_not_empty CHECK (subject <> '')
);

CREATE TABLE provider_link_windows (
    tenant_id  bigint      NOT NULL,
    user_id    bigint      NOT NULL,
    opened_at  timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT provider_link_windows_expiry_after_opening CHECK (expires_at > opened_at)
);
CREATE INDEX provider_link_windows_expiry ON provider_link_windows (expires_at);

CREATE TABLE provider_sign_ins (
    tenant_id        bigint       NOT NULL REFERENCES tenants (id),
    state_hash       bytea        NOT NULL,
    issuer           varchar(255) NOT NULL,
    nonce            varchar(64)  NOT NULL,
    code_verifier    varchar(128) NOT NULL,
    client_challenge varchar(43)  NOT NULL,
    client_state     varchar(43)  NOT NULL,
    return_port      integer      NOT NULL,
    created_at       timestamptz  NOT NULL,
    expires_at       timestamptz  NOT NULL,
    PRIMARY KEY (tenant_id, state_hash),
    CONSTRAINT provider_sign_ins_sha256 CHECK (octet_length(state_hash) = 32),
    CONSTRAINT provider_sign_ins_client_challenge_shape
        CHECK (client_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    CONSTRAINT provider_sign_ins_client_state_shape CHECK (client_state ~ '^[A-Za-z0-9_-]{43}$'),
    CONSTRAINT provider_sign_ins_return_port CHECK (return_port BETWEEN 1 AND 65535),
    CONSTRAINT provider_sign_ins_lifetime
        CHECK (expires_at > created_at AND expires_at - created_at <= interval '10 minutes')
);
CREATE INDEX provider_sign_ins_expiry ON provider_sign_ins (tenant_id, expires_at);

CREATE TABLE provider_sign_in_codes (
    tenant_id        bigint      NOT NULL,
    code_hash        bytea       NOT NULL,
    user_id          bigint      NOT NULL,
    client_challenge varchar(43) NOT NULL,
    created_at       timestamptz NOT NULL,
    expires_at       timestamptz NOT NULL,
    PRIMARY KEY (tenant_id, code_hash),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT provider_sign_in_codes_sha256 CHECK (octet_length(code_hash) = 32),
    CONSTRAINT provider_sign_in_codes_client_challenge_shape
        CHECK (client_challenge ~ '^[A-Za-z0-9_-]{43}$'),
    CONSTRAINT provider_sign_in_codes_lifetime
        CHECK (expires_at > created_at AND expires_at - created_at <= interval '60 seconds')
);
CREATE INDEX provider_sign_in_codes_user ON provider_sign_in_codes (tenant_id, user_id);
CREATE INDEX provider_sign_in_codes_expiry ON provider_sign_in_codes (tenant_id, expires_at);

ALTER TABLE user_sessions
    ADD COLUMN started_with varchar(8) NOT NULL DEFAULT 'password',
    ADD COLUMN ends_at timestamptz,
    ADD CONSTRAINT user_sessions_started_with CHECK (started_with IN ('password', 'provider')),
    ADD CONSTRAINT user_sessions_provider_session_ends
        CHECK ((started_with = 'provider') = (ends_at IS NOT NULL)),
    ADD CONSTRAINT user_sessions_ends_within_twelve_hours
        CHECK (ends_at > created_at AND ends_at - created_at <= interval '12 hours'),
    ADD CONSTRAINT user_sessions_expiry_by_its_end CHECK (expires_at <= ends_at);

-- Whether tenant `for_tenant` has a local administrator who could sign in with a password and
-- manage the system.
CREATE FUNCTION tenant_has_local_administrator(for_tenant bigint) RETURNS boolean
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT EXISTS (
            SELECT FROM local_administrators AS a
              JOIN "user" AS u
                ON u.tenant_id = a.tenant_id AND u.id = a.user_id AND u.enabled
              JOIN user_passwords AS p
                ON p.tenant_id = a.tenant_id AND p.user_id = a.user_id
              JOIN user__roles AS ur
                ON ur.tenant_id = a.tenant_id AND ur.parent = a.user_id
              JOIN "role" AS r
                ON r.tenant_id = ur.tenant_id AND r.id = ur.role
               AND r.role_name = 'System Manager'
             WHERE a.tenant_id = for_tenant
        )
    $$;

-- Refuses the change that would leave a tenant whose passwords are off without a local
-- administrator (see the head of this file).
CREATE FUNCTION keep_local_administrator() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    DECLARE
        for_tenant bigint;
        passwords_on boolean;
        rule text := TG_TABLE_NAME || '_keeps_local_administrator';
    BEGIN
        IF TG_OP = 'INSERT' THEN
            for_tenant := NEW.tenant_id;
        ELSE
            for_tenant := OLD.tenant_id;
        END IF;
        -- The lock: an update, so that a concurrent change is seen whatever the isolation level.
        UPDATE sign_in_providers AS p
           SET password_sign_in = p.password_sign_in
         WHERE p.tenant_id = for_tenant
        RETURNING p.password_sign_in INTO passwords_on;
        -- No provider (NULL), or passwords on for everybody: nothing to keep.
        IF passwords_on IS DISTINCT FROM false THEN
            RETURN NULL;
        END IF;
        IF NOT tenant_has_local_administrator(for_tenant) THEN
            IF TG_TABLE_NAME = 'user' AND TG_OP = 'UPDATE' THEN
                rule := 'user_enabled_keeps_local_administrator';
            END IF;
            RAISE EXCEPTION 'password sign-in is off, so the tenant must keep a local administrator who is enabled, has a password and is a System Manager'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME, CONSTRAINT = rule;
        END IF;
        RETURN NULL;
    END
    $$;

-- Refuses to remove a provider while passwords are off: nobody but the local administrators could
-- sign in.
CREATE FUNCTION sign_in_providers_keep() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF NOT OLD.password_sign_in THEN
            RAISE EXCEPTION 'password sign-in is off, so the provider cannot be removed'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'sign_in_providers_keep';
        END IF;
        RETURN OLD;
    END
    $$;

-- Refuses a link to another issuer than the tenant's, or with no open window for its user.
CREATE FUNCTION provider_links_need_open_window() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        IF NOT EXISTS (
            SELECT FROM provider_link_windows AS w
              JOIN sign_in_providers AS p ON p.tenant_id = w.tenant_id
             WHERE w.tenant_id = NEW.tenant_id AND w.user_id = NEW.user_id
               AND p.issuer = NEW.issuer AND w.expires_at > NEW.linked_at
        ) THEN
            RAISE EXCEPTION 'linking is not open for this user and provider'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'provider_links_need_open_window';
        END IF;
        RETURN NEW;
    END
    $$;

-- Makes a tenant's first provider wait for the sign-ins under way that found none (see the head of
-- this file).
CREATE FUNCTION sign_in_providers_wait_for_sign_ins() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        UPDATE tenants AS t SET name = t.name WHERE t.id = NEW.tenant_id;
        RETURN NEW;
    END
    $$;

-- The issuer and the password rule of tenant `for_tenant`'s provider, its row and the tenant's
-- share-locked until the transaction ends; no row when it has none. The second statement sees what
-- committed while the first waited.
CREATE FUNCTION lock_sign_in_provider(for_tenant bigint)
    RETURNS TABLE (issuer text, password_sign_in boolean)
    LANGUAGE sql
    VOLATILE
    SECURITY DEFINER
    AS $$
        SELECT t.id FROM tenants AS t WHERE t.id = for_tenant FOR SHARE;
        SELECT p.issuer::text, p.password_sign_in
          FROM sign_in_providers AS p
         WHERE p.tenant_id = for_tenant
           FOR SHARE
    $$;

-- The search path is pinned to this schema, then pg_temp last, so no session's objects can stand
-- in for these tables (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
DECLARE
    signature text;
BEGIN
    FOREACH signature IN ARRAY ARRAY[
        'tenant_has_local_administrator(bigint)',
        'keep_local_administrator()',
        'sign_in_providers_keep()',
        'provider_links_need_open_window()',
        'sign_in_providers_wait_for_sign_ins()',
        'lock_sign_in_provider(bigint)'
    ] LOOP
        EXECUTE format(
            'ALTER FUNCTION %1$I.%2$s SET search_path = pg_catalog, %1$I, pg_temp',
            current_schema(), signature);
    END LOOP;
END
$$;
REVOKE EXECUTE ON FUNCTION
    tenant_has_local_administrator(bigint),
    keep_local_administrator(),
    sign_in_providers_keep(),
    provider_links_need_open_window(),
    sign_in_providers_wait_for_sign_ins(),
    lock_sign_in_provider(bigint)
    FROM PUBLIC;
GRANT EXECUTE ON FUNCTION lock_sign_in_provider(bigint) TO erpcraft_app;

CREATE TRIGGER sign_in_providers_wait_for_sign_ins
    BEFORE INSERT ON sign_in_providers
    FOR EACH ROW EXECUTE FUNCTION sign_in_providers_wait_for_sign_ins();
CREATE TRIGGER sign_in_providers_insert_keeps_local_administrator
    AFTER INSERT ON sign_in_providers
    FOR EACH ROW WHEN (NOT NEW.password_sign_in)
    EXECUTE FUNCTION keep_local_administrator();
-- Not on an update that leaves the value as it is, which is what the function's own lock does.
CREATE TRIGGER sign_in_providers_keeps_local_administrator
    AFTER UPDATE ON sign_in_providers
    FOR EACH ROW WHEN (OLD.password_sign_in AND NOT NEW.password_sign_in)
    EXECUTE FUNCTION keep_local_administrator();
CREATE TRIGGER sign_in_providers_keep
    BEFORE DELETE ON sign_in_providers
    FOR EACH ROW EXECUTE FUNCTION sign_in_providers_keep();
CREATE TRIGGER local_administrators_keeps_local_administrator
    AFTER UPDATE OR DELETE ON local_administrators
    FOR EACH ROW EXECUTE FUNCTION keep_local_administrator();
CREATE TRIGGER user_passwords_keeps_local_administrator
    AFTER DELETE ON user_passwords
    FOR EACH ROW EXECUTE FUNCTION keep_local_administrator();
CREATE TRIGGER user_enabled_keeps_local_administrator
    AFTER UPDATE OF enabled ON "user"
    FOR EACH ROW WHEN (OLD.enabled AND NOT NEW.enabled)
    EXECUTE FUNCTION keep_local_administrator();
CREATE TRIGGER user_keeps_local_administrator
    AFTER DELETE ON "user"
    FOR EACH ROW EXECUTE FUNCTION keep_local_administrator();
CREATE CONSTRAINT TRIGGER user__roles_keeps_local_administrator
    AFTER UPDATE OR DELETE ON user__roles
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION keep_local_administrator();

CREATE TRIGGER provider_links_need_open_window
    BEFORE INSERT OR UPDATE ON provider_links
    FOR EACH ROW EXECUTE FUNCTION provider_links_need_open_window();

ALTER TABLE security_events
    DROP CONSTRAINT security_events_event,
    DROP CONSTRAINT security_events_actor;

ALTER TABLE security_events
    ALTER COLUMN user_id DROP NOT NULL,
    ADD COLUMN provider_issuer varchar(255),
    ADD CONSTRAINT security_events_event
        CHECK (event IN ('password_changed', 'password_reset', 'agent_key_created',
                         'agent_key_revoked', 'provider_set', 'provider_changed',
                         'provider_removed', 'password_sign_in_off', 'password_sign_in_on',
                         'local_admin_added', 'local_admin_removed', 'provider_link_opened',
                         'provider_link_made', 'provider_link_removed')),
    -- About the tenant, or about one of its users.
    ADD CONSTRAINT security_events_user
        CHECK ((event IN ('provider_set', 'provider_changed', 'provider_removed',
                          'password_sign_in_off', 'password_sign_in_on')) = (user_id IS NULL)),
    -- The user's own act, or somebody else's; a missing user or actor is never "the same".
    ADD CONSTRAINT security_events_actor
        CHECK ((event IN ('password_changed', 'provider_link_made'))
               = coalesce(actor_user_id = user_id, false)),
    ADD CONSTRAINT security_events_by_operator
        CHECK (event IN ('password_changed', 'password_reset', 'provider_link_made')
               OR os_user IS NOT NULL),
    ADD CONSTRAINT security_events_provider_issuer
        CHECK ((event IN ('provider_set', 'provider_changed', 'provider_removed',
                          'provider_link_made')) = (provider_issuer IS NOT NULL));

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON sign_in_providers, local_administrators, provider_links, provider_link_windows,
    provider_sign_ins, provider_sign_in_codes FROM erpcraft_app, PUBLIC;

GRANT SELECT ON sign_in_providers, local_administrators, provider_link_windows TO erpcraft_app;
GRANT SELECT, INSERT ON provider_links TO erpcraft_app;
GRANT SELECT, INSERT, DELETE ON provider_sign_ins, provider_sign_in_codes TO erpcraft_app;
GRANT INSERT (started_with, ends_at) ON user_sessions TO erpcraft_app;
GRANT INSERT (provider_issuer) ON security_events TO erpcraft_app;

-- The application may sign people in through a provider; it may not choose the provider, the
-- password rule or who is exempt from it, open linking, or move a link or a session's end.
DO $$
DECLARE
    settings text;
BEGIN
    FOREACH settings IN ARRAY ARRAY['sign_in_providers', 'local_administrators',
                                    'provider_link_windows'] LOOP
        IF has_any_column_privilege('erpcraft_app', settings, 'INSERT')
           OR has_any_column_privilege('erpcraft_app', settings, 'UPDATE')
           OR has_table_privilege('erpcraft_app', settings, 'DELETE')
           OR has_table_privilege('erpcraft_app', settings, 'TRUNCATE') THEN
            RAISE EXCEPTION 'erpcraft_app may change %; only the owner may', settings;
        END IF;
        IF NOT has_table_privilege('erpcraft_app', settings, 'SELECT') THEN
            RAISE EXCEPTION 'erpcraft_app can''t read %', settings;
        END IF;
    END LOOP;
    IF has_any_column_privilege('erpcraft_app', 'provider_links', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'provider_links', 'DELETE')
       OR has_table_privilege('erpcraft_app', 'provider_links', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change or remove a link; only the owner may';
    END IF;
    IF has_column_privilege('erpcraft_app', 'user_sessions', 'ends_at', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'user_sessions', 'started_with', 'UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may move a session''s end; nobody may';
    END IF;
    IF has_column_privilege('erpcraft_app', 'security_events', 'os_user', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app may write an operator''s event; only the owner may';
    END IF;
    IF NOT has_table_privilege('erpcraft_app', 'provider_links', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'provider_sign_ins', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'provider_sign_ins', 'DELETE')
       OR NOT has_table_privilege('erpcraft_app', 'provider_sign_in_codes', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'provider_sign_in_codes', 'DELETE')
       OR NOT has_column_privilege('erpcraft_app', 'user_sessions', 'ends_at', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app lacks what signing in through a provider needs';
    END IF;
END
$$;

RESET ROLE;
