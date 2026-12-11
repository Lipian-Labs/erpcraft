---
id: ledger-kernel
name: Verified ledger kernel
paths:
  - "crates/erpcraft-ledger-kernel/**"
---

This crate is verified with Verus. Each public function's `ensures` clause carries the Lean theorem of the same name in `erpcraft-spec/`, and the crate README maps one to the other.

Flag: a weakened or removed `ensures` clause; any `assume`, `admit` or `#[verifier::external_body]` without a written reason; a changed function whose Lean theorem or README row did not change with it; a new limit or constant without its reason in the README; a dependency other than `vstd`. Indexing and arithmetic lints are allowed here because Verus proves them; do not flag those.
