# Changelog

What changes for the people who run and use ERPCraft, newest first, in the form of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/). Nothing has been released yet. This file starts on 2026-12-15; what came before it is in the git history of `develop`.

## Unreleased

### Added

- AI agents can read and change records through the Model Context Protocol, at `/mcp` on the server. It is off until `ERPCRAFT_MCP=on` is set; see [Setting up one server](docs/setup.md), step 10 (#98).
- Agent keys, the only credential `/mcp` accepts: `erpcraft-admin agent-key create`, `list` and `revoke`. A key acts as one user, is shown once, and may only read unless it is made with `--allow-writes` (#98).
- A record's history names the agent key a change was made with (`agent_key_id`, `null` for any other change) (#98).
- People can sign in with the account they have at their organisation: Microsoft Entra ID, or any OpenID Connect provider. A tenant names its provider with `erpcraft-admin sign-in-provider set`, and the server needs two new settings for it, `ERPCRAFT_PUBLIC_URL` and `ERPCRAFT_SECRETS_DIR`; see [Setting up one server](docs/setup.md), step 11. A tenant without a provider works as before (#102).
- A user is linked to their account at the provider on their first sign-in, while an administrator has opened linking for them: `erpcraft-admin sign-in-link open` and `remove` (#102).
- Password sign-in can be turned off for a tenant that has a provider, for everyone but its local administrators: `erpcraft-admin password-sign-in off` and `on`, `local-admin add`, `remove` and `list` (#102).
- People can sign in with their account in their organisation's LDAP directory: Active Directory, OpenLDAP, FreeIPA or 389 Directory Server, over LDAPS or StartTLS only. They type their directory user name and password into ERPCraft's own sign-in screen. A tenant names its directory with `erpcraft-admin sign-in-directory set` and can try it with `sign-in-directory check`; the service account's password and the directory's CA certificates are files in `ERPCRAFT_SECRETS_DIR`. With `sign-in-link open --directory-user`, an administrator names the one directory account that may become a user's, for directories where people can change their own email (#103).
- A session started through a directory ends at its next refresh once the account is disabled, expired, locked or removed in the directory, and after 12 hours at most. While the directory can't be reached, sessions go on and nobody is locked out by failed sign-ins (#103).

### Upgrading

- Run `erpcraft-admin migrate` before starting the new server: there are three new migrations, `20261224090000_agent_keys`, `20261225090000_sign_in_providers` and `20261226090000_sign_in_directories`. The last marks every provider already set up as an OpenID Connect one and changes nothing else.
