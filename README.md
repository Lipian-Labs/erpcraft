<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/erpcraft-banner-ace-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/brand/erpcraft-banner-ace-light.svg">
  <img src="docs/brand/erpcraft-banner-ace-dark.svg" alt="ERPCraft, by Lipian Labs" width="100%">
</picture>

# ERPCraft

An open-source ERP suite in Rust, ported from ERPNext (PostgreSQL, a GPUI desktop app, a WASM web app), whose general ledger is backed by machine-checked proofs.

**Status:** Phase 0, the proof spike, is done; Phase 1 (the platform) started on 2026-12-09 (issue #9 of the earlier private tracker). The repository has been public since 2026-12-11.

- [The plan](docs/plan.md): scope, licence, architecture, the proof layers, the standards and the phases.
- [What the proofs cost](docs/phase0-proof-cost.md): the Phase 0 spike's measurements.
- [Setting up one server](docs/setup.md): the database and its roles, the migrations, a tenant and its first user with `erpcraft-admin`, the server, and a first sign-in.
- [The changelog](CHANGELOG.md): what changes for the people who run and use ERPCraft.
- The blueprint and the proof reports as a site: published from `develop` at <https://lipian-labs.github.io/erpcraft/>, or built locally with `cargo xtask docs --serve` ([docs/site](docs/site/README.md)).

## Where it comes from

ERPCraft is a port of [ERPNext](https://github.com/frappe/erpnext) to Rust. Files ported from ERPNext stay under GPL-3.0 and carry the notice of Frappe Technologies Pvt. Ltd. and contributors; see `CLAUDE.md` for the header rules. ERPNext is a trademark of Frappe Technologies Pvt. Ltd.; ERPCraft is not affiliated with or endorsed by Frappe.

## Licence

AGPL-3.0-only as a whole, with files ported from ERPNext under GPL-3.0-only (combined under GPLv3 section 13). The licence files are added in Phase 0.
