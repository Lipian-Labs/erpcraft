---
name: erpcraft-babysit-pr
description: "Use after pushing an ERPCraft pull request: the local check before each push, waiting for CI without flooding the API, reading failures, and handling review comments."
---

# Watching a pull request through CI and review

Adapted from tstack's babysit-pr (https://github.com/t3dotgg/tstack, MIT; see `.claude/skills/LICENSE-tstack`).

## Before each push
Run the local checks in `CONTRIBUTING.md`. Every push restarts CI: batch fixes, and don't push only to catch up with `develop`.

## Waiting
- Don't write a polling loop. Use the tool the session has for watching a pull request, or `gh pr checks <N> --watch --interval 90`. Never poll faster than once a minute.
- After a push, check that the result you read belongs to the pushed commit before acting on it.
- CodeRabbit reviews every pull request that is ready for review (`.coderabbit.yaml`; drafts are skipped) a few minutes after it opens or after a push. Mark a draft ready before waiting for its review. Wait for its review as well as CI before calling the pull request done.

## Reading the results
- The newest run of a check counts. A red run that was cancelled or superseded is not a failure.
- A failure in code you touched: fix the code. The same failure on `develop`'s latest run: not yours; say so with the link to that run.
- Never change an expected value, loosen a check or `#[ignore]` a test to get green (`.claude/skills/erpcraft-ledger-rules/SKILL.md`).
- Re-run a job only when the runner broke it (lost runner, failed checkout), once.

## Review comments
- Follow `.claude/skills/erpcraft-coderabbit/SKILL.md` after the pull request opens and after every push: every finding is checked, fixed or answered, and its thread resolved, until `scripts/review-threads.sh count <N>` prints 0 on the head commit.
- Check every unresolved comment against the current code; a push doesn't resolve a finding.
- Fix findings about crashes, wrong books, data loss and security. Answer the rest in one line with your reason.
- Keep the pull request at its size: list extras as follow-up issues instead of adding them.
- No status comments; comment only when it says something new.

## Conflicts
Merge the latest `develop` in, or rebase and push with `--force-with-lease`. Never force-push `main`, `develop` or a branch someone else works on.

## CI approval and merging
```mermaid
flowchart TD
    open["Pull request ready for review, or pushed"] --> fast["Fast checks: format, clippy, licences"]
    open --> review["CodeRabbit reviews"]
    fast --> gate{"ci-approved label?"}
    gate -- "no" --> wait["ci: pending, waiting for ci-approved"]
    wait -. "owner adds ci-approved" .-> heavy
    gate -- "yes" --> heavy["Heavy checks: tests on Linux and Windows, Postgres, Lean, Verus, Kani, blueprint"]
    heavy --> ci["ci: green when every job passed"]
    review --> threads["Threads fixed or answered, then resolved"]
    ci --> merge{"merge-approved label?"}
    threads --> merge
    merge -- "yes" --> done["GitHub squash-merges and deletes the branch"]
```

- The one required check is `ci` (`.github/workflows/ci.yml`, after SolidFab's): a commit status the "CI gate" job posts, green only when every job it needs passed.
- Without `ci-approved`, only the fast checks run and `ci` stays pending (yellow) with "the heavy checks wait for the ci-approved label" on purpose: it is not a failure to fix, and the run itself is green so nobody gets a failure email. The heavy jobs show as skipped. Never add `ci-approved` or `merge-approved` yourself unless the owner tells you to for that pull request.
- A fast check that fails is a real failure: fix it before asking for approval.
- With the label on, every push runs everything. Any other label (merge-approved, CodeRabbit's, triage) starts a run where every job is skipped and nothing is posted, so `ci` keeps the real run's status; don't read those skipped jobs as anything.
- With `merge-approved` on, GitHub merges by itself when `ci` is green and the threads are resolved. A push after that restarts CI and the merge waits for it.
- Triage labels are added by "Label by changed files" (`scripts/triage-labels.sh`) and by CodeRabbit; "Keep needs-triage in step" only runs for issues and shows as skipped on a pull request.

## When it is done
Checks green, CodeRabbit's review of the head commit in (or its word that the commit holds nothing for it to review), every thread answered and resolved (`scripts/review-threads.sh count <N>` prints 0). You never merge it: the owner does. Until it merges, say plainly that it is open and pending.
