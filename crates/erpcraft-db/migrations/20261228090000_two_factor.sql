-- SPDX-License-Identifier: AGPL-3.0-only
-- Two-factor sign-in (part of #23): a user may turn on a code from an authenticator app (TOTP,
-- RFC 6238), and from then on a password, or a directory's password, starts no session without a
-- code or one of the user's recovery codes. Written new; none is a record type. Opt-in per user: a
-- user with no row here signs in as before.
--
-- - `two_factor_secrets`: one row per user who has begun or finished setting it up. The shared
--   secret is never stored: erpcraft-auth derives it from a key the servers keep in a file
--   (`two-factor-key`) and this row's random `salt`, with HMAC-SHA256 over the tenant and the user.
--   `key_id` is the first 8 bytes of a SHA-256 of that key, so a key that changed is told apart
--   from a wrong code. `confirmed_at` is NULL while the user is setting it up, and set once, when
--   a first right code confirms it: only then is it on. `last_used_step` is the newest 30-second
--   step a code was accepted for; a code works once, because a step is taken only when it is newer
--   than this, and the column only goes up (`two_factor_secrets_forward_only`). A set-up never
--   confirmed is deleted by the next one.
-- - `two_factor_recovery_codes`: ten per user, made when the factor is confirmed and again when the
--   user asks for new ones, each stored as the SHA-256 of its 16 base32 characters (80 random
--   bits, so a fast hash is right). `used_at` is set once, by the sign-in that spends it
--   (`two_factor_recovery_codes_used_once`). They go with the secret (`ON DELETE CASCADE`).
-- - `sign_in_attempts.outcome` takes two more values. `wrong_code`: the password was right and the
--   code (of either kind) was not; it counts as a failure towards the account and address limits,
--   as `failed` does. `code_required`: the password was right and no code came; neither a failure
--   nor a success, so somebody who knows only the password cannot clear the failures with it. Both
--   name the user (`user_id`, NULL for every other outcome is allowed), because the limit of ten
--   wrong codes in a day is the user's, whatever name they typed: their email at the password form
--   or their name at the directory. The partial index serves that count.
-- - `user_sessions.second_factor`: how the code of a session was given (`totp` or
--   `recovery_code`), NULL for none. `user_sessions_need_second_factor` refuses a session started
--   with a password, or through the tenant's directory, with no second factor for a user whose
--   factor is on: an old server left running, or a path that forgot the code, fails to sign such a
--   user in instead of letting the password alone in. A session through an OpenID Connect provider
--   needs none: the provider's own rules apply there. The function is SECURITY DEFINER, so it
--   reads the true state of the user's factor whoever inserts the session; nobody may call it.
-- - `security_events` takes five more events: `two_factor_enabled`, `two_factor_disabled`,
--   `recovery_code_used` and `recovery_codes_replaced` are the user's own acts (their actor is the
--   user, as for `password_changed`); `two_factor_reset` is an operator's (`erpcraft-admin user
--   reset-two-factor`), so the application role, which cannot write `os_user`, can forge none.
-- - Row-level security: both tables carry the `tenant_isolation` policy, as every per-tenant table
--   does (`20261227090000_tenant_isolation.sql`).
-- - Grants: the application role reads both tables; inserts a set-up's salt and key id, and
--   recovery codes; updates only `confirmed_at`, `last_used_step` and `used_at`; deletes a set-up
--   (the next set-up, turning it off) and recovery codes (new ones). It never updates a salt, a key
--   id or a code's hash. It inserts `user_sessions.second_factor` and `sign_in_attempts.user_id`.
--
-- What it does not protect from: somebody who can run SQL as the application role can delete a
-- user's factor, as they can set the user's password hash (`docs/setup.md`). Two-factor sign-in
-- protects from a stolen or guessed password, not from a stolen database login.
--
-- Existing rows: none is rewritten. The new columns are NULL for every existing row, which is
-- what they mean for it (no code was given, no user is named), and no one has a factor yet. The
-- checks are added and validated at once: no database holds real books yet
-- (`.claude/skills/erpcraft-schema-changes`).
--
-- Personal data: rows of both tables hold user ids and go with the user. A salt and a hash of a
-- recovery code say nothing about the person. `sign_in_attempts.user_id` names a user, like the
-- email beside it, and like it has no key: the attempts outlive the user.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE two_factor_secrets (
    tenant_id      bigint      NOT NULL,
    user_id        bigint      NOT NULL,
    salt           bytea       NOT NULL,
    key_id         bytea       NOT NULL,
    created_at     timestamptz NOT NULL,
    confirmed_at   timestamptz,
    last_used_step bigint,
    PRIMARY KEY (tenant_id, user_id),
    FOREIGN KEY (tenant_id, user_id) REFERENCES "user" ("tenant_id", "id") ON DELETE CASCADE,
    CONSTRAINT two_factor_secrets_salt_length CHECK (octet_length(salt) = 32),
    CONSTRAINT two_factor_secrets_key_id_length CHECK (octet_length(key_id) = 8),
    CONSTRAINT two_factor_secrets_confirmed_after_creation CHECK (confirmed_at >= created_at),
    CONSTRAINT two_factor_secrets_step_not_negative CHECK (last_used_step >= 0),
    -- A step is taken only by a confirmed factor, or by the code that confirms it.
    CONSTRAINT two_factor_secrets_step_once_confirmed
        CHECK (last_used_step IS NULL OR confirmed_at IS NOT NULL)
);

CREATE TABLE two_factor_recovery_codes (
    tenant_id  bigint      NOT NULL,
    user_id    bigint      NOT NULL,
    code_hash  bytea       NOT NULL,
    created_at timestamptz NOT NULL,
    used_at    timestamptz,
    PRIMARY KEY (tenant_id, user_id, code_hash),
    FOREIGN KEY (tenant_id, user_id) REFERENCES two_factor_secrets (tenant_id, user_id)
        ON DELETE CASCADE,
    CONSTRAINT two_factor_recovery_codes_sha256 CHECK (octet_length(code_hash) = 32),
    CONSTRAINT two_factor_recovery_codes_used_after_creation CHECK (used_at >= created_at)
);

ALTER TABLE sign_in_attempts
    DROP CONSTRAINT sign_in_attempts_outcome;

ALTER TABLE sign_in_attempts
    ADD COLUMN user_id bigint,
    ADD CONSTRAINT sign_in_attempts_outcome
        CHECK (outcome IN ('succeeded', 'failed', 'refused', 'wrong_code', 'code_required')),
    -- An attempt that reached the code names the user whose password was right.
    ADD CONSTRAINT sign_in_attempts_code_names_user
        CHECK (outcome NOT IN ('wrong_code', 'code_required') OR user_id IS NOT NULL);

-- One user's wrong codes, by time: the limit of ten in a day.
CREATE INDEX sign_in_attempts_wrong_codes
    ON sign_in_attempts (tenant_id, user_id, attempted_at)
    WHERE outcome = 'wrong_code';

ALTER TABLE user_sessions
    ADD COLUMN second_factor varchar(13),
    ADD CONSTRAINT user_sessions_second_factor
        CHECK (second_factor IN ('totp', 'recovery_code'));

-- Refuses a change that would take a factor's confirmation back or move its step backwards.
CREATE FUNCTION two_factor_secrets_forward_only() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF OLD.confirmed_at IS NOT NULL
           AND NEW.confirmed_at IS DISTINCT FROM OLD.confirmed_at THEN
            RAISE EXCEPTION 'a confirmed two-factor sign-in stays confirmed until it is removed'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'two_factor_secrets_forward_only';
        END IF;
        IF OLD.last_used_step IS NOT NULL
           AND (NEW.last_used_step IS NULL OR NEW.last_used_step < OLD.last_used_step) THEN
            RAISE EXCEPTION 'the last step a code was taken for only goes up'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'two_factor_secrets_forward_only';
        END IF;
        RETURN NEW;
    END
    $$;

-- Refuses a change to a recovery code that was used already.
CREATE FUNCTION two_factor_recovery_codes_used_once() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF OLD.used_at IS NOT NULL AND NEW.used_at IS DISTINCT FROM OLD.used_at THEN
            RAISE EXCEPTION 'a recovery code works once'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'two_factor_recovery_codes_used_once';
        END IF;
        RETURN NEW;
    END
    $$;

-- Refuses a session started with a password, or through the tenant's directory, with no second
-- factor, for a user whose factor is on (see the head of this file).
CREATE FUNCTION user_sessions_need_second_factor() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        IF NEW.second_factor IS NULL
           AND (NEW.started_with = 'password'
                OR EXISTS (SELECT FROM sign_in_providers AS p
                            WHERE p.tenant_id = NEW.tenant_id AND p.kind = 'ldap'))
           AND EXISTS (SELECT FROM two_factor_secrets AS s
                        WHERE s.tenant_id = NEW.tenant_id AND s.user_id = NEW.user_id
                          AND s.confirmed_at IS NOT NULL) THEN
            RAISE EXCEPTION 'this user signs in with a second factor, and the session has none'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'user_sessions_need_second_factor';
        END IF;
        RETURN NEW;
    END
    $$;

-- The search path is pinned to this schema, then pg_temp last, so no session's objects can stand
-- in for these tables (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
DECLARE
    signature text;
BEGIN
    FOREACH signature IN ARRAY ARRAY[
        'two_factor_secrets_forward_only()',
        'two_factor_recovery_codes_used_once()',
        'user_sessions_need_second_factor()'
    ] LOOP
        EXECUTE format(
            'ALTER FUNCTION %1$I.%2$s SET search_path = pg_catalog, %1$I, pg_temp',
            current_schema(), signature);
    END LOOP;
END
$$;
REVOKE EXECUTE ON FUNCTION
    two_factor_secrets_forward_only(),
    two_factor_recovery_codes_used_once(),
    user_sessions_need_second_factor()
    FROM PUBLIC;

CREATE TRIGGER two_factor_secrets_forward_only
    BEFORE UPDATE ON two_factor_secrets
    FOR EACH ROW EXECUTE FUNCTION two_factor_secrets_forward_only();
CREATE TRIGGER two_factor_recovery_codes_used_once
    BEFORE UPDATE ON two_factor_recovery_codes
    FOR EACH ROW EXECUTE FUNCTION two_factor_recovery_codes_used_once();
CREATE TRIGGER user_sessions_need_second_factor
    BEFORE INSERT ON user_sessions
    FOR EACH ROW EXECUTE FUNCTION user_sessions_need_second_factor();

ALTER TABLE security_events
    DROP CONSTRAINT security_events_event,
    DROP CONSTRAINT security_events_actor,
    DROP CONSTRAINT security_events_by_operator;

ALTER TABLE security_events
    ADD CONSTRAINT security_events_event
        CHECK (event IN ('password_changed', 'password_reset', 'agent_key_created',
                         'agent_key_revoked', 'provider_set', 'provider_changed',
                         'provider_removed', 'password_sign_in_off', 'password_sign_in_on',
                         'local_admin_added', 'local_admin_removed', 'provider_link_opened',
                         'provider_link_made', 'provider_link_removed', 'two_factor_enabled',
                         'two_factor_disabled', 'two_factor_reset', 'recovery_code_used',
                         'recovery_codes_replaced')),
    -- The user's own act, or somebody else's; a missing user or actor is never "the same".
    ADD CONSTRAINT security_events_actor
        CHECK ((event IN ('password_changed', 'provider_link_made', 'two_factor_enabled',
                          'two_factor_disabled', 'recovery_code_used', 'recovery_codes_replaced'))
               = coalesce(actor_user_id = user_id, false)),
    ADD CONSTRAINT security_events_by_operator
        CHECK (event IN ('password_changed', 'password_reset', 'provider_link_made',
                         'two_factor_enabled', 'two_factor_disabled', 'recovery_code_used',
                         'recovery_codes_replaced')
               OR os_user IS NOT NULL);

-- Row-level security, as every per-tenant table has it.
ALTER TABLE two_factor_secrets ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON two_factor_secrets
    USING ("tenant_id" = current_tenant_id()) WITH CHECK ("tenant_id" = current_tenant_id());
ALTER TABLE two_factor_recovery_codes ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON two_factor_recovery_codes
    USING ("tenant_id" = current_tenant_id()) WITH CHECK ("tenant_id" = current_tenant_id());

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON two_factor_secrets, two_factor_recovery_codes FROM erpcraft_app, PUBLIC;

GRANT SELECT, DELETE ON two_factor_secrets, two_factor_recovery_codes TO erpcraft_app;
GRANT INSERT (tenant_id, user_id, salt, key_id, created_at) ON two_factor_secrets TO erpcraft_app;
GRANT UPDATE (confirmed_at, last_used_step) ON two_factor_secrets TO erpcraft_app;
GRANT INSERT (tenant_id, user_id, code_hash, created_at)
    ON two_factor_recovery_codes TO erpcraft_app;
GRANT UPDATE (used_at) ON two_factor_recovery_codes TO erpcraft_app;
GRANT INSERT (second_factor) ON user_sessions TO erpcraft_app;
GRANT INSERT (user_id) ON sign_in_attempts TO erpcraft_app;

-- The closing checks: the grants are what the head of this file says, both tables have the one
-- policy and none forces it, the triggers are there, and every SECURITY DEFINER function the
-- application may execute is still guarded and has its search path pinned.
DO $$
DECLARE
    here oid := (SELECT n.oid FROM pg_namespace AS n WHERE n.nspname = current_schema());
    missing text;
    unguarded text;
BEGIN
    IF has_column_privilege('erpcraft_app', 'two_factor_secrets', 'salt', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'two_factor_secrets', 'key_id', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'two_factor_secrets', 'tenant_id', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'two_factor_secrets', 'user_id', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'two_factor_recovery_codes', 'code_hash', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'two_factor_recovery_codes', 'user_id', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'two_factor_secrets', 'TRUNCATE')
       OR has_table_privilege('erpcraft_app', 'two_factor_recovery_codes', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may rewrite a salt, a key id or a code; nobody may';
    END IF;
    IF has_column_privilege('erpcraft_app', 'user_sessions', 'second_factor', 'UPDATE')
       OR has_column_privilege('erpcraft_app', 'sign_in_attempts', 'user_id', 'UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change how a session began or whose attempt it was';
    END IF;
    IF NOT has_table_privilege('erpcraft_app', 'two_factor_secrets', 'SELECT')
       OR NOT has_any_column_privilege('erpcraft_app', 'two_factor_secrets', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'two_factor_secrets', 'DELETE')
       OR NOT has_column_privilege('erpcraft_app', 'two_factor_secrets', 'last_used_step', 'UPDATE')
       OR NOT has_column_privilege('erpcraft_app', 'two_factor_secrets', 'confirmed_at', 'UPDATE')
       OR NOT has_any_column_privilege('erpcraft_app', 'two_factor_recovery_codes', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'two_factor_recovery_codes', 'DELETE')
       OR NOT has_column_privilege('erpcraft_app', 'two_factor_recovery_codes', 'used_at', 'UPDATE')
       OR NOT has_column_privilege('erpcraft_app', 'user_sessions', 'second_factor', 'INSERT')
       OR NOT has_column_privilege('erpcraft_app', 'sign_in_attempts', 'user_id', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app lacks what two-factor sign-in needs';
    END IF;

    SELECT string_agg(c.relname, ', ' ORDER BY c.relname) INTO missing
      FROM pg_class AS c
     WHERE c.relnamespace = here
       AND c.relname IN ('two_factor_secrets', 'two_factor_recovery_codes')
       AND (NOT c.relrowsecurity OR c.relforcerowsecurity
            OR (SELECT count(*) FROM pg_policy AS p WHERE p.polrelid = c.oid) <> 1
            OR NOT EXISTS (SELECT FROM pg_policy AS p
                            WHERE p.polrelid = c.oid AND p.polname = 'tenant_isolation'
                              AND p.polcmd = '*' AND p.polpermissive
                              AND p.polroles = ARRAY[0::oid]));
    IF missing IS NOT NULL THEN
        RAISE EXCEPTION 'tables without the tenant_isolation policy alone: %', missing;
    END IF;

    IF (SELECT count(*) FROM pg_trigger AS t
          JOIN pg_class AS c ON c.oid = t.tgrelid
         WHERE c.relnamespace = here AND NOT t.tgisinternal AND t.tgenabled = 'O'
           AND t.tgname IN ('two_factor_secrets_forward_only',
                            'two_factor_recovery_codes_used_once',
                            'user_sessions_need_second_factor')) <> 3 THEN
        RAISE EXCEPTION 'a trigger of two-factor sign-in is missing or disabled';
    END IF;

    SELECT string_agg(f.oid::regprocedure::text, ', ' ORDER BY f.oid::regprocedure::text)
      INTO unguarded
      FROM pg_proc AS f
     WHERE f.pronamespace = here
       AND f.prosecdef
       AND f.prorettype <> 'trigger'::regtype
       AND has_function_privilege('erpcraft_app', f.oid, 'EXECUTE')
       AND (NOT (f.prosrc ~ 'require_(no_)?tenant\('
                 OR f.proname IN ('tenant_id_by_name', 'api_delete_expired_idempotency_keys',
                                  'api_delete_old_rate_limit_windows'))
            OR NOT EXISTS (SELECT FROM unnest(f.proconfig) AS setting
                            WHERE setting LIKE 'search\_path=pg\_catalog, %, pg\_temp'));
    IF unguarded IS NOT NULL THEN
        RAISE EXCEPTION 'SECURITY DEFINER functions the application may call without a guard: %',
            unguarded;
    END IF;
END
$$;

RESET ROLE;
