# ERPCraft: instructions for Claude

ERPCraft is an ERP suite in Rust: an open-source port of ERPNext. Read `docs/plan.md` first: it holds every decision so far (scope, licence, architecture, proofs, standards, platforms, phases).

## Porting from ERPNext (the licence rules)

ERPNext's source is at `../erpnext` (GPL-3.0, Copyright Frappe Technologies Pvt. Ltd. and contributors). Read it, search it and port from it freely. It also runs as a black box at http://127.0.0.1:8090 (see `docs/reference-erpnext.md`) for comparing behaviour and reports.

Every file follows these rules:

- **A file with code ported, translated or closely adapted from ERPNext** starts with:

  ```rust
  // SPDX-License-Identifier: GPL-3.0-only
  // Ported from ERPNext (<path in erpnext, e.g. erpnext/accounts/general_ledger.py>),
  // Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
  // Modified by the ERPCraft contributors: translated to Rust, <YYYY-MM-DD>.
  ```

  List every ERPNext file it draws on. Keep the header when the file changes later.
- **A file written new** starts with `// SPDX-License-Identifier: AGPL-3.0-only`.
- **Frappe framework code** (MIT) may be ported too: keep its copyright line and say MIT in the header next to our SPDX tag.
- **Other Frappe apps in the suite** (`docs/plan.md`, "Sources beyond ERPNext") are checked out next to ERPNext and ported the same way, each under its own licence:
  - `../hrms` and `../webshop` (GPL-3.0): the ERPNext header above, naming the app and its path (`Ported from Frappe HR (hrms/hr/doctype/…)`).
  - `../payments` (MIT): as for the framework.
  - `../crm`, `../helpdesk`, `../print_designer` (AGPL-3.0): the file is `AGPL-3.0-only` and still carries the notice:

    ```rust
    // SPDX-License-Identifier: AGPL-3.0-only
    // Ported from Frappe Helpdesk (<path in helpdesk>),
    // Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, AGPL-3.0.
    // Modified by the ERPCraft contributors: translated to Rust, <YYYY-MM-DD>.
    ```

  Use the copyright line the source file or its repository carries. Their product names (Frappe HR, Frappe CRM, Frappe Helpdesk) are Frappe's too: never in ERPCraft's branding.
- When unsure whether a file is "ported", mark it GPL-3.0-only: the wrong way round is the only mistake that matters.
- Code from other projects only if its licence is compatible with AGPL-3.0 (GPL-3, LGPL-3, MIT, Apache-2.0, BSD…), with the same kind of header. Never code with no licence or a proprietary one.
- **Trademark:** "ERPNext" and its logo belong to Frappe. Never use them in ERPCraft's name, logo, crate names or branding. Saying "a port of ERPNext" in docs is fine.

Why: ERPCraft as a whole is AGPL-3.0-only. GPLv3 section 13 lets GPL-3.0 parts be combined with an AGPL-3.0 work, but the ported parts stay GPL-3.0 and must carry Frappe's notice and say they were modified (GPLv3 section 5a).

## Skills

Project skills live in `.claude/skills/` (index in its `README.md`): ground rules, crash safety, ledger rules, proofs, tests, schema changes, and the pull-request workflow. Load the one for the area before changing it.

## Decisions (2026-12-09)

- Licence AGPL-3.0-only for ERPCraft as a whole; ported files GPL-3.0-only. Fully open source: no commercial licence, so no CLA. The sheet-metal modules are open too.
- Public on GitHub since 2026-12-11 (`github.com/lipian-labs/erpcraft`), a fresh repository under Lipian Labs; no company is named anywhere in it.
- Linux is the main server platform; Linux and Windows desktop from day one; macOS/iOS later (no Apple device yet). CI on both. No Windows-only APIs in ERPCraft crates.
- Money is integers in minor units (ISO 4217 scales), never floating point.
- Books backed by proofs: Lean 4 model, Verus on a small pure `erpcraft-ledger-kernel`, Kani and proptest, TLA+ for concurrency, Postgres constraints as the last line. The math is written up in a LaTeX blueprint (`docs/blueprint/`) and every run's results in Quarto reports (`reports/`).
- Phase 0 (the proof spike) finished on 2026-12-09. Phase 1 (the platform) started on 2026-12-09, at the user's word; its work is the sub-issues of #9.
- `develop` is the default branch and trunk: every pull request targets it. `main` holds releases; a release merges `develop` into `main`.
