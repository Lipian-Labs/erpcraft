---
name: erpcraft-full-stop
description: "Use when asked to take an ERPCraft change all the way to a pull request that is ready for review, with nobody watching: prove it, review it yourself, file it, watch it to green, and stop. Never merges."
---

# Full stop: from change to a ready pull request

Adapted from tstack's full-stop (https://github.com/t3dotgg/tstack, MIT; see `.claude/skills/LICENSE-tstack`).

You own the change until its pull request is green and ready for the owner. Then you stop.

## Never
- Merge or auto-merge a pull request, push to `develop` or `main`, or bypass a branch rule.
- Ask another agent to do any of these.

## Steps
1. **Finish the change.** Read `CLAUDE.md`, the plan section and the skill for the area. Make the smallest change that does what the issue asks.
2. **Prove it** with evidence you saw yourself: the failing case, then the same case passing; the local checks green; for the books, expected values derived by hand or from ERPNext.
3. **Review it yourself.** Read the whole diff against `origin/develop` once more against: `.claude/skills/erpcraft-ground-rules/SKILL.md` (headers, porting, names), `.claude/skills/erpcraft-crash-safety/SKILL.md`, `.claude/skills/erpcraft-ledger-rules/SKILL.md` for anything that posts, `.claude/skills/erpcraft-proofs/SKILL.md` for theorems. One topic, no stray files, nothing the goal doesn't need.
4. **File it** with `.claude/skills/erpcraft-file-pr/SKILL.md`.
5. **Watch it** with `.claude/skills/erpcraft-babysit-pr/SKILL.md` until CI is green.
6. **Stop** and report.

## Report
Lead with the verdict: ready for review, or blocked (what blocks it, what you tried, what is needed). Then the pull request's title and link, the head commit, your proof, and what is still open. Say plainly that it is open and not merged.
