---
name: erpcraft-ground-rules
description: "Use before porting anything from ERPNext, adding a dependency, copying code from any other project, or naming something in ERPCraft: licence headers, what may be copied, dependencies, the ERPNext trademark and ERPCraft's names."
---

# Licences, porting and names

ERPCraft is AGPL-3.0-only as a whole and ports ERPNext (GPL-3.0). Both licences hold only if every file says which it is. The reasons are in `docs/plan.md`, "Licence".

## Porting from ERPNext
- ERPNext's source (`../erpnext`) may be read, searched and ported. Its running copy (`docs/reference-erpnext.md`) is the oracle for differential tests.
- A file with code ported, translated or closely adapted from ERPNext starts with the `GPL-3.0-only` header from `CONTRIBUTING.md`: the ERPNext files it draws on, Frappe's copyright line, and the dated "Modified by the ERPCraft contributors" line. Keep it when the file changes.
- A file written new starts with `SPDX-License-Identifier: AGPL-3.0-only`.
- Unsure whether it counts as ported: mark it `GPL-3.0-only`. Only the other mistake matters.
- Port the logic and the rules, not Frappe's shape. ERPNext is dynamic, metadata-driven Python; ERPCraft is typed crates over a proven kernel. Translate what the code does, not how Frappe dispatches it.
- The port issue (`Port from ERPNext` form) lists the source files and the behaviour in our words; that text becomes the module's spec.

## Other projects
- Code from another project only under a licence compatible with AGPL-3.0 (GPL-3, LGPL-3, MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0), with its copyright line kept in the header.
- Never code with no licence, a proprietary licence or GPL-2.0-only.
- Frappe framework code is MIT: keep its copyright line and say MIT next to our tag.

## Dependencies
- `cargo deny check` (`deny.toml`) is the rule; say in the pull request which crate you add and why.
- Prefer maintained, widely used crates. The kernel (`erpcraft-ledger-kernel`) takes no dependencies beyond what Verus needs.

## Names
- Crates `erpcraft-*`, binaries `erpcraft-*`, environment variables `ERPCRAFT_*`.
- "ERPNext" and its logo are Frappe's trademarks: never in a crate, binary, UI string, icon or branding. "A port of ERPNext" in docs is fine.
- ERPCraft's own terms for record types and fields may follow ERPNext's where that helps users coming from it; that is a naming choice, not a reason to copy Frappe's structure.

## Checks
`scripts/check-spdx.sh` and `cargo deny check` run in CI (`.github/workflows/ci.yml`).
