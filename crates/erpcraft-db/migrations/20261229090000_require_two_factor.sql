-- SPDX-License-Identifier: AGPL-3.0-only
-- A tenant's rule that requires two-factor sign-in (part of #23): nobody (the default, two-factor
-- sign-in stays each person's choice), the tenant's administrators (its users with the System
-- Manager role), or everyone. Written new; not a record type.
--
-- - `tenants.require_two_factor`: `nobody`, `administrators` or `everyone`
--   (`tenants_require_two_factor`). On the tenant's own row, and not beside `password_sign_in`
--   on `sign_in_providers`: that row exists only while the tenant has a provider and goes when it
--   is removed, and the rule holds for a tenant with none. The tenant's row is also the one every
--   sign-in step share-locks already (`lock_sign_in_provider`,
--   `20261225090000_sign_in_providers.sql`), so a change of the rule, an update of that row, waits
--   for a step under way that read it, and a step that waited reads the new rule. Turning one's
--   own factor off looks at the rule under that lock, so the rule and the change cannot cross.
-- - What the rule does is erpcraft-auth's and erpcraft-server's: a person it covers whose factor
--   is off may still sign in with their password, to set the factor up, and nothing else until it
--   is on; they cannot turn it off while covered. Someone who can sign in only through an OpenID
--   Connect provider is not covered (no code is ever asked of them), nor are API keys and agent
--   keys (not sign-ins).
-- - `security_events` takes three more events, one for each value the rule is set to:
--   `two_factor_required_nobody`, `two_factor_required_admins` and
--   `two_factor_required_everyone`. They are about the tenant, so they name no user
--   (`security_events_user`), and they are an operator's, so only the tables' owner can write one
--   (`security_events_by_operator` already demands an `os_user` for every event it does not list).
-- - Row-level security: `tenants` keeps its `tenant_isolation` policy
--   (`20261227090000_tenant_isolation.sql`); a new column changes nothing of it.
-- - Grants: the application role reads `tenants` (a table grant, so the new column too) and still
--   may not insert, update or delete a row: only the set-up program (`erpcraft-admin`), as the
--   table's owner, sets the rule.
--
-- Existing rows: `ADD COLUMN ... NOT NULL DEFAULT 'nobody'` with a constant default rewrites no
-- row, and `nobody` is what every tenant did until now. The check is added and validated at once:
-- no database holds real books yet (`.claude/skills/erpcraft-schema-changes`), and `tenants` is a
-- small table.
--
-- Personal data: none. The rule is an organisation's setting, and the events name no one.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE tenants
    ADD COLUMN require_two_factor varchar(14) NOT NULL DEFAULT 'nobody',
    ADD CONSTRAINT tenants_require_two_factor
        CHECK (require_two_factor IN ('nobody', 'administrators', 'everyone'));

ALTER TABLE security_events
    DROP CONSTRAINT security_events_event,
    DROP CONSTRAINT security_events_user;

ALTER TABLE security_events
    ADD CONSTRAINT security_events_event
        CHECK (event IN ('password_changed', 'password_reset', 'agent_key_created',
                         'agent_key_revoked', 'provider_set', 'provider_changed',
                         'provider_removed', 'password_sign_in_off', 'password_sign_in_on',
                         'local_admin_added', 'local_admin_removed', 'provider_link_opened',
                         'provider_link_made', 'provider_link_removed', 'two_factor_enabled',
                         'two_factor_disabled', 'two_factor_reset', 'recovery_code_used',
                         'recovery_codes_replaced', 'two_factor_required_nobody',
                         'two_factor_required_admins', 'two_factor_required_everyone')),
    -- About the tenant, or about one of its users.
    ADD CONSTRAINT security_events_user
        CHECK ((event IN ('provider_set', 'provider_changed', 'provider_removed',
                          'password_sign_in_off', 'password_sign_in_on',
                          'two_factor_required_nobody', 'two_factor_required_admins',
                          'two_factor_required_everyone')) = (user_id IS NULL));

-- The closing checks: the application role reads the rule and cannot change it, the check is
-- there, the operator alone can write the new events, and `tenants` still has its one policy.
DO $$
DECLARE
    here oid := (SELECT n.oid FROM pg_namespace AS n WHERE n.nspname = current_schema());
BEGIN
    IF has_any_column_privilege('erpcraft_app', 'tenants', 'INSERT')
       OR has_any_column_privilege('erpcraft_app', 'tenants', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'tenants', 'DELETE')
       OR has_table_privilege('erpcraft_app', 'tenants', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change tenants; only the owner may';
    END IF;
    IF NOT has_column_privilege('erpcraft_app', 'tenants', 'require_two_factor', 'SELECT') THEN
        RAISE EXCEPTION 'erpcraft_app can''t read the rule that requires two-factor sign-in';
    END IF;
    IF has_column_privilege('erpcraft_app', 'security_events', 'os_user', 'INSERT') THEN
        RAISE EXCEPTION 'erpcraft_app may write an operator''s event; only the owner may';
    END IF;
    IF NOT EXISTS (SELECT FROM pg_constraint AS k
                     JOIN pg_class AS c ON c.oid = k.conrelid
                    WHERE c.relnamespace = here AND c.relname = 'tenants'
                      AND k.conname = 'tenants_require_two_factor' AND k.convalidated) THEN
        RAISE EXCEPTION 'the check on tenants.require_two_factor is missing';
    END IF;
    IF NOT EXISTS (SELECT FROM pg_class AS c
                    WHERE c.relnamespace = here AND c.relname = 'tenants'
                      AND c.relrowsecurity AND NOT c.relforcerowsecurity
                      AND (SELECT count(*) FROM pg_policy AS p WHERE p.polrelid = c.oid) = 1
                      AND EXISTS (SELECT FROM pg_policy AS p
                                   WHERE p.polrelid = c.oid AND p.polname = 'tenant_isolation'))
    THEN
        RAISE EXCEPTION 'tenants is not under the tenant_isolation policy alone';
    END IF;
END
$$;

RESET ROLE;
