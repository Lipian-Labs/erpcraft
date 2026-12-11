-- SPDX-License-Identifier: AGPL-3.0-only
-- Tenant Settings' default permission rules (#13). The record type had none, so once the HTTP API
-- checked permissions on its routes nobody could read or change a tenant's settings, not even a
-- System Manager. Written new.
--
-- - System Manager reads and writes; every signed-in user (the All role) reads, because every
--   screen formats dates, times and numbers with these settings. A single record type has no
--   create or delete.
-- - The rules join `permission_defaults`, and every tenant gets them, as the attachments
--   migration did for its record type (`20261214100000_roles_and_permissions.sql` explains the
--   seeding). A tenant that already has a rule of its own for Tenant Settings keeps it and gets
--   none of these: the seeding only fills a record type that has no rule at all.

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

-- BEGIN generated from erpcraft_meta::default_permissions(&erpcraft_core::platform_schema()):
-- the rows of the record type whose rules this migration adds.
INSERT INTO permission_defaults (record_type, role_name, if_owner,
        "read", "write", "create", "delete", "submit", "cancel", "amend", "report", "export")
    VALUES
    ('tenant_settings', 'System Manager', false, true, true, false, false, false, false, false, false, false),
    ('tenant_settings', 'All', false, true, false, false, false, false, false, false, false, false);
-- END generated

SELECT tenant_add_standard_permissions(id) FROM tenants;

RESET ROLE;
