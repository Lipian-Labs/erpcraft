# Skills for working on ERPCraft

Project skills for contributors and their coding assistants, in the [Agent Skills](https://agentskills.io) format: one folder per skill, loaded when its description matches the task.

| Skill | Loads when the agent |
|---|---|
| [`erpcraft-ground-rules`](erpcraft-ground-rules/SKILL.md) | ports from ERPNext, adds a dependency, copies code or names something: licence headers, porting, trademark |
| [`erpcraft-crash-safety`](erpcraft-crash-safety/SKILL.md) | writes non-test Rust or handles outside input: never panic, typed errors, hostile input |
| [`erpcraft-ledger-rules`](erpcraft-ledger-rules/SKILL.md) | changes posting, valuation or their tests: one implementation, kernel-only writes, derived expected values |
| [`erpcraft-proofs`](erpcraft-proofs/SKILL.md) | states or proves a theorem: Lean, Verus, Kani, proptest, blueprint, run reports |
| [`erpcraft-tests`](erpcraft-tests/SKILL.md) | writes or runs tests: placement, Postgres tests, differential tests against ERPNext |
| [`erpcraft-schema-changes`](erpcraft-schema-changes/SKILL.md) | changes the schema or a record type: migrations, insert-only ledger tables |
| [`erpcraft-file-pr`](erpcraft-file-pr/SKILL.md) | opens or updates a pull request |
| [`erpcraft-babysit-pr`](erpcraft-babysit-pr/SKILL.md) | has pushed a pull request: CI, failures, review comments |
| [`erpcraft-coderabbit`](erpcraft-coderabbit/SKILL.md) | has CodeRabbit comments on a pull request: check, fix or answer, and resolve every thread |
| [`erpcraft-after-merge`](erpcraft-after-merge/SKILL.md) | sees a pull request merge: retarget stacked ones, delete the branch and worktree, update `develop` |
| [`erpcraft-full-stop`](erpcraft-full-stop/SKILL.md) | takes a change to a ready pull request with nobody watching; never merges |
| [`erpcraft-council`](erpcraft-council/SKILL.md) | splits work across subagents: agents write on their own branches, the manager builds, proves, pushes and opens one pull request per issue |

The engineering rules are adapted from the SolidFab project. `erpcraft-file-pr`, `erpcraft-babysit-pr` and `erpcraft-full-stop` are adapted from [tstack](https://github.com/t3dotgg/tstack) by Theo Browne, MIT licence ([LICENSE-tstack](LICENSE-tstack)).
