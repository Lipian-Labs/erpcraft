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

## Where things are

There is no `src` folder at the top: each part of ERPCraft is a crate with its own, under `crates/<name>/src`.

| Looking for | Folder |
|---|---|
| The server (the HTTP API) | [`crates/erpcraft-server`](crates/erpcraft-server/README.md) |
| The desktop program | [`crates/erpcraft-desktop`](crates/erpcraft-desktop/README.md) |
| The set-up program, `erpcraft-admin` | [`crates/erpcraft-admin`](crates/erpcraft-admin/README.md) |
| The screens | [`crates/erpcraft-ui-model`](crates/erpcraft-ui-model/README.md) (what they show and do) and [`crates/erpcraft-ui`](crates/erpcraft-ui/README.md) (how they are drawn) |
| The record types (Company, User and the rest) | [`crates/erpcraft-core`](crates/erpcraft-core/README.md) |
| The database schema and its migrations | [`crates/erpcraft-db`](crates/erpcraft-db/README.md) |
| The verified posting rules | [`crates/erpcraft-ledger-kernel`](crates/erpcraft-ledger-kernel/README.md) |
| Every other crate | [`crates`](crates/README.md) |
| The Lean model of the books | [`erpcraft-spec`](erpcraft-spec/README.md) |
| The plan, the guides and the blueprint | [`docs`](docs) |
| The proof and test reports | [`reports`](reports/README.md) |
| The docs site builder (`cargo xtask docs`) | [`xtask`](xtask/README.md) |

## Where it comes from

ERPCraft is a port of [ERPNext](https://github.com/frappe/erpnext) to Rust. Files ported from ERPNext stay under GPL-3.0 and carry the notice of Frappe Technologies Pvt. Ltd. and contributors; see `CLAUDE.md` for the header rules. ERPNext is a trademark of Frappe Technologies Pvt. Ltd.; ERPCraft is not affiliated with or endorsed by Frappe.

## Licence

AGPL-3.0-only as a whole, with files ported from ERPNext under GPL-3.0-only (combined under GPLv3 section 13). The licence files are added in Phase 0.
