# erpcraft-ledger-kernel

The pure posting rules: money in minor units, journals, balances, allocation. This is the verified part of ERPCraft: each Lean theorem in `erpcraft-spec/` that applies to a kernel function is that function's Verus `ensures` clause, under the same name. `#![no_std]`, no I/O, no floating point, builds for native and `wasm32-unknown-unknown`.

```sh
cargo test -p erpcraft-ledger-kernel            # ordinary tests, stable Rust
cd crates/erpcraft-ledger-kernel
cargo verus verify                             # the proofs (Verus, pinned in CI)
```

## Proven

| Function | Lean theorem | What Verus proves |
|---|---|---|
| `post` | `ERPCraft.journal_balance`, `ERPCraft.post_keeps_journal` | a journal within limits is accepted exactly when it balances in every currency; the posted journal is the one given; each refusal names its true cause |
| `allocate` | `ERPCraft.allocate_sum`, `ERPCraft.allocate_within_one_unit` | the parts add up to exactly the total; each part `p` for weight `w` has `\|p·W − total·w\| < W`; each part is the cumulative-rounding part of the model; inputs within limits with a positive weight total are always accepted |

Every arithmetic step is proven free of overflow and every index in bounds, which is why this crate allows clippy's `indexing_slicing` and `arithmetic_side_effects` lints (`src/lib.rs`).

## Limits

| Constant | Value | Why |
|---|---|---|
| `MAX_POSTINGS` | 10^6 | a journal's per-currency sum stays inside `i128` |
| `MAX_AMOUNT` | 10^24 minor units | the same |
| `MAX_PARTS` | 10^6 | allocation loop bound |
| `MAX_WEIGHT_TOTAL` | 10^12 | `total · cumulative weight` stays under 10^36, inside `i128` |

Inputs beyond a limit are refused with a typed error, never truncated.

## Files

| File | What it holds |
|---|---|
| `src/lib.rs` | The crate root, its lint exceptions and the public re-exports |
| `src/journal.rs` | `Posting`, `post`, `Posted`, the balance specs and their lemmas |
| `src/currency.rs` | The ISO 4217 table (List One, 2026-09-17): `currency` and `minor_units` per numeric code |
| `src/allocation.rs` | `allocate`, the cumulative-rounding specs, `floor_div` and their lemmas |
| `src/tests.rs` | Worked cases matching `erpcraft-spec/ERPCraftSpec/Examples.lean` |

## Decisions

- Money is `i128` minor units; a currency is its ISO 4217 numeric code (`u16`). `minor_units(code)` gives its decimal places from the ISO 4217 table; a code with no minor units (gold, SDR, testing) or no current currency is a typed error. The table is plain data, not verified: update it from SIX's List One when ISO publishes an amendment.
- An account is its record id, an `i64`, because every record id is a Postgres `bigint` (`docs/plan.md`, "Records are keyed by numeric id") and `ledger_postings.account_id` stores it. The proofs never look at the account: `post` balances per currency, whatever the accounts.
- Allocation uses cumulative rounding, as in the Lean model; floor division goes through unsigned division so it matches the mathematical floor for negative totals (credits) too.
- `vstd` is pinned to the Verus release CI verifies with; its proof-only lemmas are imported under `cfg(verus_only)` so a normal build never sees them.
- `post` totals every currency in one pass into a table with a slot per `u16` code (1 MiB), then checks the currencies in posting order, so the time is linear in the journal and the error names the first unbalanced currency.
- Nothing writes to the ledger except through this crate.
