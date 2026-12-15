# Contributing to ERPCraft

ERPCraft is an open-source port of ERPNext to Rust. Decisions live in [`docs/plan.md`](docs/plan.md); work is tracked in issues, one milestone per phase.

## Licence headers (required on every source file)

CI fails a file without an SPDX header (`scripts/check-spdx.sh`).

- **Written new:** first line `// SPDX-License-Identifier: AGPL-3.0-only` (`#` for TOML, YAML, shell and Python, `--` for SQL and Lean, `%` for LaTeX).
- **Ported, translated or closely adapted from ERPNext:**

  ```rust
  // SPDX-License-Identifier: GPL-3.0-only
  // Ported from ERPNext (erpnext/accounts/general_ledger.py),
  // Copyright (c) Frappe Technologies Pvt. Ltd. and contributors, GPL-3.0.
  // Modified by the ERPCraft contributors: translated to Rust, 2026-12-09.
  ```

  List every ERPNext file it draws on and keep the header when the file changes later.
- **From Frappe framework (MIT):** keep its copyright line and say MIT next to our tag.
- When unsure whether a file counts as ported, mark it `GPL-3.0-only`.
- Code from other projects only under a licence compatible with AGPL-3.0, with the same kind of header. Never code with no licence or a proprietary one.
- Never use the ERPNext name or logo in ERPCraft's name, crates, UI or branding.

## Dependencies

`cargo deny check` (`deny.toml`) allows only licences compatible with AGPL-3.0. Say in the pull request which dependency you add and why.

## Before a pull request

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
cargo deny check
scripts/check-spdx.sh
```

Non-test code never panics: `unwrap`, `expect`, `panic!`, indexing and unchecked arithmetic are denied workspace-wide (`Cargo.toml`), and `unsafe` is forbidden. A change to the ledger kernel or posting code also passes the proof gates (`docs/plan.md`, "CI gates").

## Reading the docs site

`cargo xtask docs --serve` builds the blueprint and the proof reports and serves them at http://127.0.0.1:8000/erpcraft/ in the Lipian Labs website's shell (it needs Node.js 22.23.4 or later for the Astro build); `--reports-only` leaves the blueprint out on a machine without TeX and leanblueprint (`docs/site/README.md`).

## Branches

`develop` is the trunk: branch off it and open every pull request against it. `main` holds releases only; it moves when a release merges `develop` into it, and nothing else is pushed or merged into `main` directly.

## Writing Markdown

Write each paragraph and each list item on one line, and let the editor or GitHub wrap it. Don't break lines inside a sentence. Line breaks stay where a format needs them: code blocks, tables, front matter, licence texts and commit messages.

## Labels

- **Kind:** `bug`, `enhancement`, `documentation`, `proof`, `port`, `licence`, `accessibility`.
- **Area:** `module:*`, one per plan module, and `area:ci` for workflows, CI and repository settings (not `ci`, so it can't be mistaken for `ci-approved`).
- **Priority:** `priority:high`, `priority:normal`, `priority:low`.
- **Status:** `needs-triage`, `ci-approved`, `merge-approved`.

Bots add some of them:
- On a pull request, the Triage labels workflow adds area and kind labels by the files changed (`scripts/triage-labels.sh`). It only adds labels and never replaces the set.
- CodeRabbit adds `bug`, `enhancement`, `port`, `licence` and `accessibility` from its review (`.coderabbit.yaml`).
- Every new issue gets `needs-triage`. It comes off when the owner sets a milestone or a `priority:*` label.

Priority, `ci-approved` and `merge-approved` are only ever set by the owner. A label you remove by hand comes back on the next push that changes matching files; to keep it off for good, change the rule in `scripts/triage-labels.sh`.

## Pull requests

One issue per pull request, with `Closes #N`. Fill in the template's checklist. Contributors keep their copyright and license their work under the file's licence; no CLA is needed.

## Approving CI and merging

Every pull request gets the fast checks at once; the heavy ones wait until the owner approves, so CodeRabbit reviews first and runner minutes go only to changes the owner has looked at. Branch protection requires one check, `ci`: a commit status the "CI gate" job posts once it has gathered every job.

```mermaid
flowchart TD
    open["Pull request ready for review, or pushed"] --> fast["Fast checks: format, clippy, licences, pictures of the screens"]
    open --> review["CodeRabbit reviews"]
    fast --> gate{"ci-approved label?"}
    gate -- "no" --> wait["ci: pending, waiting for ci-approved"]
    wait -. "owner adds ci-approved" .-> heavy
    gate -- "yes" --> heavy["Heavy checks: tests on Linux and Windows, Postgres, Lean, Verus, blueprint"]
    heavy --> ci["ci: green when every job passed"]
    review --> threads["Threads fixed or answered, then resolved"]
    ci --> merge{"merge-approved label?"}
    threads --> merge
    merge -- "yes" --> done["GitHub squash-merges and deletes the branch"]
```

1. Open the pull request. The fast checks run (format, clippy on Linux, licences and SPDX headers, and the pictures of the screens when the change can alter them) and CodeRabbit reviews it. `ci` stays pending (yellow) with "the heavy checks wait for the ci-approved label" even when the fast checks pass. That is waiting, not failing: the run is green, so no failure email goes out.
2. Once the review is in and handled, the owner adds the `ci-approved` label. The heavy checks run (tests on Linux and Windows, Postgres, Lean, Verus, the blueprint) and `ci` turns green when every job passed. Every later push runs them all again while the label stays. Removing the label reruns the fast checks and puts `ci` back to pending.
3. The owner adds the `merge-approved` label. GitHub squash-merges the pull request on its own as soon as `ci` is green and every review thread is resolved, then deletes the branch. Removing the label before then cancels the merge.

Any other label starts a run that does no work and posts nothing, so `ci` keeps the real run's status; it never cancels the real run.
