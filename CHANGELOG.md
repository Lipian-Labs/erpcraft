# Changelog

What changes for the people who run and use ERPCraft, newest first, in the form of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/). Nothing has been released yet. This file starts on 2026-12-15; what came before it is in the git history of `develop`.

## Unreleased

### Added

- AI agents can read and change records through the Model Context Protocol, at `/mcp` on the server. It is off until `ERPCRAFT_MCP=on` is set; see [Setting up one server](docs/setup.md), step 10 (#98).
- Agent keys, the only credential `/mcp` accepts: `erpcraft-admin agent-key create`, `list` and `revoke`. A key acts as one user, is shown once, and may only read unless it is made with `--allow-writes` (#98).
- A record's history names the agent key a change was made with (`agent_key_id`, `null` for any other change) (#98).

### Upgrading

- Run `erpcraft-admin migrate` before starting the new server: there is one new migration, `20261224090000_agent_keys`.
