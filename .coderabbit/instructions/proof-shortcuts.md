---
id: proof-shortcuts
name: No proof shortcuts
paths:
  - "erpcraft-spec/**"
  - "crates/erpcraft-ledger-kernel/**"
---

Flag as a critical issue any added `sorry` or `axiom` declaration in Lean, any added `assume(`, `admit(` or `#[verifier::external_body]` in the ledger kernel, and any removed or weakened `ensures` clause or theorem statement. The pull request must not merge with one of these.
