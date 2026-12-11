---
id: lean-spec
name: Lean model
paths:
  - "erpcraft-spec/**"
---

The Lean 4 model of the books (`.claude/skills/erpcraft-proofs/SKILL.md`). No `sorry`, no new `axiom`, no theorem statement weakened to make a proof go through. Theorem names must match the Verus `ensures` clauses and the blueprint. The model uses core Lean only; flag a new dependency such as Mathlib unless the pull request explains why.
