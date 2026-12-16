-- SPDX-License-Identifier: AGPL-3.0-only
-- Signing in through an organisation's LDAP directory (#103): Active Directory, OpenLDAP, FreeIPA
-- or 389 Directory Server. The person types their directory user name and password into
-- ERPCraft's own sign-in screen; the server finds their entry with a read-only service account,
-- binds as it to check the password, and starts a session as a provider's sign-in does. Written
-- new; none is a record type. Builds on `20261225090000_sign_in_providers.sql`, whose guards all
-- stay as they are.
--
-- - `sign_in_providers` learns its `kind`: `oidc` for every row there is (an OpenID Connect
--   provider, as before) or `ldap` (a directory). One provider per tenant still, of one kind or
--   the other. `client_id` and `subject_claim` are OpenID Connect's, so they are NULL for exactly
--   the `ldap` rows (`sign_in_providers_oidc_settings`). A directory's `issuer` is `ldap:` and its
--   base DN in lower case (`sign_in_providers_issuer`): it ties the account links to the
--   directory as an OpenID Connect issuer does, so with another base the old links
--   go, and with another kind of directory too (each has ids of its own), while other servers, another service account or another CA keep
--   them. `secret_name` names the service account's password; `label` is what people call the
--   directory. The constant default fills the existing rows and is dropped again, so a new row
--   always names its kind.
-- - `sign_in_directories`: a directory's own settings, one row for each `ldap` provider and none
--   for any other. `kind` says which directory it is (how a name is looked up, which attribute is
--   the stable id); `security` is `ldaps` or `starttls`, and nothing else: there is no plain LDAP
--   and no setting that skips the certificate check. `servers` are 1 to 5 `host` or `host:port`,
--   tried in order. `bind_dn` is the read-only service account. `ca_name` names a file of
--   certificates (PEM) to trust for this directory alone; NULL trusts the system's. Every DN is 1 to
--   250 characters, trimmed, with no control character and at least one `=`.
-- - The two rows go together (`sign_in_directories_match`, checked at commit): a provider of kind
--   `ldap` has its directory row, a directory row has a provider of kind `ldap`, and the provider's
--   issuer is `ldap:` with the row's base DN through `lower()`. erpcraft-auth writes the issuer
--   with the same `lower()`, so the two can never disagree about a letter. The check waits for the
--   end of the transaction because changing kind, issuer and directory takes more than one
--   statement; a foreign key, deferred too, holds the directory row to its provider.
-- - `directory_sign_ins`: a directory sign-in under way, from the moment its limits have been
--   checked until the directory has answered. The directory is asked over the network, with no
--   transaction, lock or connection held, so the limits count these rows as failures: parallel
--   guesses at one name, or from one address, cannot all pass the limit while the directory is
--   asked. `user_name` is the name as the limits key it (trimmed, lower case, a `DOMAIN\` taken
--   off), the same key space as `sign_in_attempts.email`, so signing in with a password and
--   through the directory share one limit. A row is deleted when the directory answers, and one
--   older than a minute (the directory's own time limit is 15 seconds) counts no more and is
--   deleted by the next sign-in of the tenant, or by the server's clean-up job; the index on `started_at` serves that.
-- - `provider_link_windows.subject`: the one account linking is open for, when the administrator
--   named it (`sign-in-link open --directory-user`); NULL lets any account with the user's email
--   link, as before. A directory's `mail` may be the person's own to change, so an email alone
--   does not always say whose account it is. `provider_links_need_open_window` holds the link to
--   it too.
-- - Grants: the application role reads the directory settings and writes none of them; it inserts,
--   reads and deletes the rows under way, and never updates one. Only the set-up program
--   (`erpcraft-admin`), as the tables' owner, changes a provider or a directory.
-- - The two functions are SECURITY DEFINER with a pinned search path, as the first migration's are,
--   and nobody may call them directly.
--
-- Personal data: `directory_sign_ins.user_name` is what a person typed, so it is personal; the row
-- lives until the directory answers or, were the server stopped meanwhile, until the next clean-up
-- (every five minutes), and no log ever holds it. `sign_in_directories` is an organisation's
-- configuration: its service account is not a person's. `provider_links.subject` now also holds a
-- directory's id for a person (pseudonymous), as it did a provider's.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

ALTER TABLE sign_in_providers
    DROP CONSTRAINT sign_in_providers_issuer_url,
    DROP CONSTRAINT sign_in_providers_client_id_visible,
    DROP CONSTRAINT sign_in_providers_subject_claim,
    ADD COLUMN kind varchar(4) NOT NULL DEFAULT 'oidc',
    ALTER COLUMN client_id DROP NOT NULL,
    ALTER COLUMN subject_claim DROP NOT NULL;

ALTER TABLE sign_in_providers
    ALTER COLUMN kind DROP DEFAULT,
    ADD CONSTRAINT sign_in_providers_kind CHECK (kind IN ('oidc', 'ldap')),
    -- OpenID Connect's two settings, for exactly its rows.
    ADD CONSTRAINT sign_in_providers_oidc_settings
        CHECK ((kind = 'oidc') = (client_id IS NOT NULL)
               AND (kind = 'oidc') = (subject_claim IS NOT NULL)),
    ADD CONSTRAINT sign_in_providers_client_id_visible CHECK (client_id ~ '^[!-~]+$'),
    ADD CONSTRAINT sign_in_providers_subject_claim CHECK (subject_claim IN ('sub', 'oid')),
    -- An OpenID Connect issuer as before: https, or plain http to this machine only, with no user
    -- name, query or fragment. A directory's: `ldap:` and a DN with no capital letter.
    ADD CONSTRAINT sign_in_providers_issuer
        CHECK ((kind = 'oidc'
                AND (issuer ~ '^https://[^\s?#@]+$'
                     OR issuer ~ '^http://(localhost|127\.0\.0\.1|\[::1\])(:[0-9]+)?(/[^\s?#@]*)?$'))
               OR (kind = 'ldap'
                   AND issuer ~ '^ldap:\S(.*\S)?$' AND issuer ~ '='
                   AND issuer !~ '[[:cntrl:]]' AND issuer !~ '[A-Z]'));

ALTER TABLE provider_link_windows
    ADD COLUMN subject varchar(255),
    ADD CONSTRAINT provider_link_windows_subject_not_empty CHECK (subject <> '');

-- As `20261225090000_sign_in_providers.sql` made it, and refusing another account than the one the
-- window names. Replacing it keeps its trigger and grants; the search path is pinned below again.
CREATE OR REPLACE FUNCTION provider_links_need_open_window() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        IF NOT EXISTS (
            SELECT FROM provider_link_windows AS w
              JOIN sign_in_providers AS p ON p.tenant_id = w.tenant_id
             WHERE w.tenant_id = NEW.tenant_id AND w.user_id = NEW.user_id
               AND p.issuer = NEW.issuer AND w.expires_at > NEW.linked_at
               AND (w.subject IS NULL OR w.subject = NEW.subject)
        ) THEN
            RAISE EXCEPTION 'linking is not open for this user, provider and account'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'provider_links_need_open_window';
        END IF;
        RETURN NEW;
    END
    $$;

CREATE TABLE sign_in_directories (
    tenant_id bigint       NOT NULL,
    kind      varchar(16)  NOT NULL,
    security  varchar(8)   NOT NULL,
    servers   text[]       NOT NULL,
    base_dn   varchar(250) NOT NULL,
    bind_dn   varchar(250) NOT NULL,
    ca_name   varchar(63),
    PRIMARY KEY (tenant_id),
    FOREIGN KEY (tenant_id) REFERENCES sign_in_providers (tenant_id)
        DEFERRABLE INITIALLY DEFERRED,
    CONSTRAINT sign_in_directories_kind
        CHECK (kind IN ('active-directory', 'openldap', 'freeipa', '389ds')),
    -- Encrypted only: there is no word for plain LDAP.
    CONSTRAINT sign_in_directories_security CHECK (security IN ('ldaps', 'starttls')),
    -- 1 to 5 of `host` or `host:port`: a DNS name or an IPv4 address.
    -- `array_to_string` leaves NULLs out, so they are refused first.
    CONSTRAINT sign_in_directories_servers
        CHECK (array_ndims(servers) = 1
               AND cardinality(servers) BETWEEN 1 AND 5
               AND array_position(servers, NULL) IS NULL
               -- No space inside a name: the pattern below reads them joined by one.
               AND cardinality(string_to_array(array_to_string(servers, ' '), ' ')) =
                   cardinality(servers)
               AND array_to_string(servers, ' ') ~
                   ('^[A-Za-z0-9]([A-Za-z0-9.-]{0,251}[A-Za-z0-9])?(:[0-9]{1,5})?'
                    '( [A-Za-z0-9]([A-Za-z0-9.-]{0,251}[A-Za-z0-9])?(:[0-9]{1,5})?)*$')),
    CONSTRAINT sign_in_directories_base_dn_shape
        CHECK (base_dn ~ '^\S(.*\S)?$' AND base_dn ~ '=' AND base_dn !~ '[[:cntrl:]]'),
    CONSTRAINT sign_in_directories_bind_dn_shape
        CHECK (bind_dn ~ '^\S(.*\S)?$' AND bind_dn ~ '=' AND bind_dn !~ '[[:cntrl:]]'),
    CONSTRAINT sign_in_directories_ca_name_shape CHECK (ca_name ~ '^[a-z0-9_-]+$')
);

CREATE TABLE directory_sign_ins (
    tenant_id      bigint       NOT NULL REFERENCES tenants (id),
    id             bigint       GENERATED ALWAYS AS IDENTITY,
    user_name      varchar(140) NOT NULL,
    client_address inet         NOT NULL,
    started_at     timestamptz  NOT NULL,
    PRIMARY KEY (tenant_id, id),
    CONSTRAINT directory_sign_ins_user_name_trimmed
        CHECK (user_name ~ '^\S(.*\S)?$' AND user_name !~ '[[:cntrl:]]')
);
CREATE INDEX directory_sign_ins_user_name ON directory_sign_ins (tenant_id, user_name, started_at);
CREATE INDEX directory_sign_ins_address
    ON directory_sign_ins (tenant_id, client_address, started_at);
CREATE INDEX directory_sign_ins_started ON directory_sign_ins (tenant_id, started_at);

-- Whether tenant `for_tenant`'s provider and directory rows go together: an `ldap` provider with
-- its directory and the issuer its base DN makes, or no directory at all.
CREATE FUNCTION sign_in_directory_matches(for_tenant bigint) RETURNS boolean
    LANGUAGE sql
    STABLE
    SECURITY DEFINER
    AS $$
        SELECT CASE
            WHEN p.kind IS DISTINCT FROM 'ldap' THEN d.tenant_id IS NULL
            ELSE d.tenant_id IS NOT NULL AND p.issuer = 'ldap:' || lower(d.base_dn)
        END
          FROM (SELECT for_tenant AS tenant_id) AS t
          LEFT JOIN sign_in_providers AS p ON p.tenant_id = t.tenant_id
          LEFT JOIN sign_in_directories AS d ON d.tenant_id = t.tenant_id
    $$;

-- Refuses, at commit, a provider and a directory that do not go together (see the head of this
-- file), for the tenant of the row before and after the change.
CREATE FUNCTION sign_in_directories_match() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        IF (TG_OP IN ('UPDATE', 'DELETE') AND NOT sign_in_directory_matches(OLD.tenant_id))
           OR (TG_OP IN ('INSERT', 'UPDATE') AND NOT sign_in_directory_matches(NEW.tenant_id)) THEN
            RAISE EXCEPTION 'a directory provider and its directory settings go together, and its issuer is ldap: and its base DN in lower case'
                USING ERRCODE = 'check_violation', TABLE = TG_TABLE_NAME,
                      CONSTRAINT = 'sign_in_directories_match';
        END IF;
        RETURN NULL;
    END
    $$;

-- The search path is pinned to this schema, then pg_temp last, so no session's objects can stand
-- in for these tables (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
DECLARE
    signature text;
BEGIN
    FOREACH signature IN ARRAY ARRAY[
        'sign_in_directory_matches(bigint)',
        'sign_in_directories_match()',
        'provider_links_need_open_window()'
    ] LOOP
        EXECUTE format(
            'ALTER FUNCTION %1$I.%2$s SET search_path = pg_catalog, %1$I, pg_temp',
            current_schema(), signature);
    END LOOP;
END
$$;
REVOKE EXECUTE ON FUNCTION sign_in_directory_matches(bigint), sign_in_directories_match()
    FROM PUBLIC;

-- Not on the update `keep_local_administrator` locks the row with: it sets only the password rule.
CREATE CONSTRAINT TRIGGER sign_in_providers_directory_match
    AFTER INSERT OR UPDATE OF tenant_id, kind, issuer OR DELETE ON sign_in_providers
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION sign_in_directories_match();
CREATE CONSTRAINT TRIGGER sign_in_directories_match
    AFTER INSERT OR UPDATE OR DELETE ON sign_in_directories
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION sign_in_directories_match();

-- Start from no privileges at all, so default privileges a database may have set for the owner
-- can't hand the application more than the grants below (GRANT only adds).
REVOKE ALL ON sign_in_directories, directory_sign_ins FROM erpcraft_app, PUBLIC;

GRANT SELECT ON sign_in_directories TO erpcraft_app;
GRANT SELECT, DELETE ON directory_sign_ins TO erpcraft_app;
GRANT INSERT (tenant_id, user_name, client_address, started_at)
    ON directory_sign_ins TO erpcraft_app;

-- The application may sign people in through a directory; it may not choose the directory, its
-- servers or its service account, nor move a sign-in under way in time.
DO $$
BEGIN
    IF has_any_column_privilege('erpcraft_app', 'sign_in_directories', 'INSERT')
       OR has_any_column_privilege('erpcraft_app', 'sign_in_directories', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'sign_in_directories', 'DELETE')
       OR has_table_privilege('erpcraft_app', 'sign_in_directories', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change sign_in_directories; only the owner may';
    END IF;
    IF has_any_column_privilege('erpcraft_app', 'sign_in_providers', 'INSERT')
       OR has_any_column_privilege('erpcraft_app', 'sign_in_providers', 'UPDATE') THEN
        RAISE EXCEPTION 'erpcraft_app may change sign_in_providers; only the owner may';
    END IF;
    IF has_any_column_privilege('erpcraft_app', 'directory_sign_ins', 'UPDATE')
       OR has_table_privilege('erpcraft_app', 'directory_sign_ins', 'TRUNCATE') THEN
        RAISE EXCEPTION 'erpcraft_app may rewrite a directory sign-in under way; nobody may';
    END IF;
    IF NOT has_table_privilege('erpcraft_app', 'sign_in_directories', 'SELECT')
       OR NOT has_table_privilege('erpcraft_app', 'directory_sign_ins', 'SELECT')
       OR NOT has_column_privilege('erpcraft_app', 'directory_sign_ins', 'user_name', 'INSERT')
       OR NOT has_table_privilege('erpcraft_app', 'directory_sign_ins', 'DELETE') THEN
        RAISE EXCEPTION 'erpcraft_app lacks what signing in through a directory needs';
    END IF;
END
$$;

RESET ROLE;
