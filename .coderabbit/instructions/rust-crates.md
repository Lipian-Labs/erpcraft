---
id: rust-crates
name: Rust crates
paths:
  - "crates/**/*.rs"
---

Non-test code must never panic: no `unwrap`, `expect`, `panic!`, `todo!`, `unreachable!`, slice indexing or unchecked arithmetic, no floating point for money, no `unsafe` (`.claude/skills/erpcraft-crash-safety/SKILL.md`). Errors are typed `Result`s that keep their cause. Outside input (API requests, imports, files) is validated at the boundary with size caps.

Money is `i128` minor units and every rounding is explicit and named. Nothing writes ledger rows except through `erpcraft-ledger-kernel`, and ledger tables are insert-only (`.claude/skills/erpcraft-ledger-rules/SKILL.md`). Expected values in tests never come from the code's own output.
