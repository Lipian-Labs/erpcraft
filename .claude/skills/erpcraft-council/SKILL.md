---
name: erpcraft-council
description: "Use when ERPCraft work is split across subagents (\"use two agents\", \"have agents do the issues\", parallel issues or slices): the manager splits by files, briefs each agent with its own worktree and one branch per issue, agents only write and commit, and the manager alone builds, tests, proves, pushes, opens one pull request per issue and sends each agent its own errors."
---

# Agent council: agents write, the manager ships

When several issues or slices run at once, one session manages and two agents write. The agents never build: a cold build of the workspace, Verus and the Postgres tests per agent would fight for one machine and outlive the agent's turn. The manager owns every build, check, proof run, push and pull request.

| Who | Does | Never |
|---|---|---|
| Manager | splits the work, makes the worktrees, briefs, merges each branch for checking, builds, runs clippy, tests, Verus, Lean and the Postgres tests, sends errors back, pushes, opens one pull request per issue, labels per the owner's rule, cleans up | hands an agent a build, a push or a pull request |
| Agent | reads the code and the issue, writes its part, commits on its own branch, reports | `cargo` of any kind, `lake`, `cargo verus`, Postgres, Quarto, pushing, opening pull requests, touching other worktrees, `develop` or `main`, `git stash` |

## 1. Split
- Two agents by default; more only when the owner asks.
- Split by files, not by size: no two agents edit the same file. Where both must touch one (a README Files table, a `mod` list), say so in both briefs and keep those edits to one line each.
- One issue per branch and per pull request (`erpcraft-file-pr`). Branches that add migrations each get their own timestamped file, so either can merge first (`erpcraft-schema-changes`).
- Order dependent issues inside one agent; give independent ones to different agents.

## 2. Worktrees
- The manager makes one worktree per agent under `../erpcraft-worktrees/council-<topic>`, detached at `develop`'s tip: `git worktree add --detach ../erpcraft-worktrees/council-<topic> <sha>`. Don't use the harness's own worktree isolation; ERPCraft's worktrees live outside the checkout.
- The agent makes each independent issue's branch from that same sha, inside its worktree: `git checkout -b <prefix>/<topic> <sha>`. Prefixes: `feature/`, `fix/`, `chore/`, `refactor/`, `docs/`.
- An issue that needs another issue's change branches from that issue's branch instead (`git checkout -b <prefix>/<topic> <prerequisite-branch>`), and its pull request says "Stacked on #N" (`erpcraft-file-pr`). After the prerequisite merges, retarget and rebase it (`erpcraft-after-merge`, step 2).

## 3. The brief
The agent knows nothing of the conversation. Spawn each with `Agent` in the background, both in one message, with `model: "opus"` unless the owner asks for another (left out, an agent runs on the manager's own model), and give it:
1. **Where:** its worktree path, the base sha, the branch name for each issue, and the other agent's worktree to stay out of.
2. **Do not build:** check by reading against the code; the manager builds and sends errors.
3. **Read first:** `CLAUDE.md` (licence headers), `CONTRIBUTING.md` (one line per paragraph), the skills for its area (`erpcraft-crash-safety`, `erpcraft-schema-changes`, `erpcraft-tests`, `erpcraft-proofs`, `erpcraft-ledger-rules`, `erpcraft-ground-rules`), and `gh issue view <n>` for each issue.
4. **The task:** the files and their sizes, the behaviour in a sentence each, the decisions already made (quote any that aren't on `develop` yet), and what done looks like.
5. **Limits:** files under 600 lines, functions under about 40, no panics in non-test code.
6. **Commits:** conventional, lower case, imperative, under 72 characters, body as a second `-m`, never a `Co-Authored-By` or tool-attribution line.
7. **Report:** each branch with its commits and files, what it could not be sure of without building, and every design choice it made.

## 4. Check each branch (manager)
Check one branch at a time, so an error points at one agent and one issue. In the agent's worktree, on its branch:
```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```
Then what the branch touches:
- `crates/erpcraft-ledger-kernel`: `RUSTFLAGS="" cargo verus verify` there (51 verified before Phase 1; the count only grows).
- `erpcraft-spec` or `docs/blueprint`: `lake build`, the blueprint build and its name check.
- `crates/erpcraft-db`: the Postgres tests against a throwaway cluster (`erpcraft-tests`).
- `docs/site` or `docs/style`: build and serve the site with `cargo xtask docs --serve` (`docs/site/README.md`; add `--reports-only` on a machine without TeX and leanblueprint, such as Windows outside WSL, and say in the report that the blueprint pages were not looked at) and open the changed pages at a desktop and a phone width. A fresh worktree has neither the blueprint output nor the rendered reports, so `--assemble-only` stops there until a full run has been made.
- Every branch: `scripts/check-spdx.sh`.

Read the diff against `origin/develop` too: one topic, the issue's "done" met, no stray files.

## 5. Send errors back
`SendMessage` to that agent with the exact error (file:line and message, or what the page showed against what was expected) and "fix it on your branch without building, commit, and report". Check again after its report. Fix it yourself only for a one-line slip or a formatting nit, and say so in the pull request.

To change an agent's model, or to replace one whose context is full, don't start its work over: ask it to finish the file it is on, commit and report what is left, then spawn a new agent, on the model asked for, on the same worktree and branch with that report in its brief.

## 6. Ship
- Push each clean branch and open its pull request (`erpcraft-file-pr`): `Closes #N`, the test plan with what the manager ran, the agent's design choices in "How it works".
- Label and follow it through (`erpcraft-babysit-pr`), handling CodeRabbit's findings: the manager fixes small ones, the agent gets bigger ones through `SendMessage`.
- After each merge, `erpcraft-after-merge`, but keep the agent's worktree while any branch in it is still open: delete the merged branch only, and if it is the one checked out there, first `git -C ../erpcraft-worktrees/council-<topic> checkout --detach`. Remove the worktree once all its branches have merged: `git worktree remove ../erpcraft-worktrees/council-<topic>`.

## 7. Report to the owner
What each agent did, what the manager fixed, what was checked and how, and what is unchecked (a page not opened, a test not run).
