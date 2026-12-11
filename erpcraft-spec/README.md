# erpcraft-spec

The mathematical model of ERPCraft's books, in Lean 4, and the theorems proven about it. Lean checks every proof; the build fails on any `sorry` or warning (`lakefile.toml`), and CI also refuses an `axiom` of our own (`Audit.lean`). Each theorem's name is used again in the Verus `ensures` clause of the kernel function that carries it and in the blueprint (`docs/plan.md`, "Proof reports").

```sh
cd erpcraft-spec
lake build
lake env lean Audit.lean
```

The toolchain comes from `lean-toolchain` through elan.

## Theorems

| Theorem | In plain words | Kernel function |
|---|---|---|
| `ERPCraft.journal_balance` | `post` accepts a journal exactly when its debits equal its credits in every currency | `erpcraft_ledger_kernel::post` |
| `ERPCraft.post_keeps_journal` | what `post` accepts is the journal it was given | `erpcraft_ledger_kernel::post` |
| `ERPCraft.allocate_sum` | splitting a total by weights gives parts that add up to exactly the total | `erpcraft_ledger_kernel::allocate` |
| `ERPCraft.allocate_within_one_unit` | each part is within one smallest unit of its exact share | `erpcraft_ledger_kernel::allocate` |

The proofs use only Lean's standard axioms (`propext`, `Quot.sound`, `Classical.choice`): `Audit.lean` checks that for each theorem above and that no module declares an axiom of its own, whatever its modifiers.

## Files

| File | What it holds |
|---|---|
| `lean-toolchain` | The pinned Lean version |
| `lakefile.toml` | The Lake package; warnings (and so `sorry`) fail the build |
| `ERPCraftSpec.lean` | The library root, importing every module |
| `ERPCraftSpec/Journal.lean` | Postings, journals, `Balanced`, `post`, the journal-balance theorem |
| `ERPCraftSpec/Allocation.lean` | Allocation by weights (cumulative rounding) and its two theorems |
| `ERPCraftSpec/Examples.lean` | Worked cases checked by Lean: freight split, credits, two currencies |
| `Audit.lean` | The axiom audit CI runs after the build |

## Decisions

- Amounts are integers in minor units; debits positive, credits negative.
- Allocation uses cumulative rounding (`⌊total·Cᵢ/W⌋ - ⌊total·Cᵢ₋₁/W⌋`): the parts telescope to the total, and each is within one unit of its share, for negative totals too.
- No Mathlib: the model needs only core Lean, which keeps CI fast.
