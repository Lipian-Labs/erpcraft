---
name: erpcraft-proofs
description: "Use when stating or proving a theorem about the books: the Lean model (erpcraft-spec), Verus ensures clauses in erpcraft-ledger-kernel, Kani harnesses, proptest properties, TLA+ models, or the blueprint and run reports that document them."
---

# Proofs and how they are written up

The five layers and the theorem list are in `docs/plan.md`, "How we prove the books are right". Proofs cover the kernel and the model; never claim they prove the UI, a tax rate or user input.

## One theorem, one name, four places
Each theorem has one name, used everywhere:
1. **Lean** (`erpcraft-spec`): `theorem ERPCraft.<name>`, proven with no `sorry` and no new `axiom`.
2. **Verus** (`erpcraft-ledger-kernel`): the kernel function's `ensures` clause carries the theorem, with a comment naming the Lean declaration.
3. **Blueprint** (`docs/blueprint/`): the statement in mathematical notation and plain words, `\lean{ERPCraft.<name>}` and the kernel function, `\leanok` only once Lean has checked it.
4. **Run report** (`reports/`): shows it proven on that run.

A change to one means changing all four in the same pull request. The blueprint build fails on a name that no longer exists.

## Lean
- Toolchain from `lean-toolchain` through elan; build with `lake build`. CI fails on `sorry`.
- Keep the model small: accounts, postings, journals, ledger as a sequence, balances as sums. Model what the kernel does, not ERPNext's tables.

## Verus
- Kernel code is plain Rust plus `verus!` specs; `cargo build` still builds it, Verus verifies it.
- Every arithmetic step is proven not to overflow. Loop invariants and `decreases` clauses are written, not inferred.
- Keep the kernel small and pure so proofs stay affordable; move anything with I/O out.

## Kani and proptest
- Kani (WSL or Linux CI; no Windows build): bounded harnesses for fiddly small-input code (money parsing and formatting, currency conversion, numbering series).
- proptest: random sequences of real operations through the server and database, checking the theorems' statements against the stored data after each step.

## Reports
- The blueprint builds a PDF and an HTML site (`leanblueprint`); run reports are Quarto `.qmd` in `reports/`, rendered from the JSON each tool writes in CI. Rendered output is never committed (`.gitignore`); CI keeps it as an artifact and releases attach it.
