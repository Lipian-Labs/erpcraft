---
name: erpcraft-ledger-rules
description: "Use when changing anything that posts to the ledger or values stock: the ledger kernel, journals, balances, allocation, period close, valuation, or any test or expected value for them. One implementation, no fix flags, nothing writes the ledger except the kernel, and expected values only with a derivation."
---

# Ledger rules

The ledger kernel is `crates/erpcraft-ledger-kernel`: pure, `#![no_std]`, proven with Verus. The proof workflow is `.claude/skills/erpcraft-proofs/SKILL.md`; these are the rules for changing it and the code that calls it.

## Nothing writes the ledger except the kernel
- Every journal is built and checked by the kernel (`post`) before anything stores it. No module inserts ledger rows itself, and no SQL outside `erpcraft-db`'s posting path touches ledger tables.
- Ledger tables are insert-only. A correction is a reversing journal, never an `UPDATE` or `DELETE`.
- A posting into a closed period is refused, by the kernel and again by Postgres.

## One implementation
- Each rule (posting, allocation, rounding, currency conversion, FIFO and moving-average valuation, period close) has exactly one implementation, in the kernel or in the one module that owns it. Search before you write; improve the existing one.
- When ERPNext computes something in several places, ERPCraft still has one: port the rule once and call it from every place that needs it.

## Money
- Integers in minor units (`i128`), with the ISO 4217 scale table. Never `f32`/`f64` (denied by clippy), never a decimal string carried around as a number.
- Every rounding is explicit and named (the rounding mode is part of the function's name or its arguments). Where rounding leaves a remainder, the allocation rule decides who gets it.

## No fix flags
- A fix always runs. Don't add an off-by-default switch, a "legacy" mode or a flag that keeps the old wrong path alive.
- When a fix changes results, show which results move and why the new ones are right.

## Expected values
- Never take an expected value from your own run, never loosen a check to fit new output, never mark a test `#[ignore]`.
- An expected value comes from a derivation (hand-worked journal, closed form), from the accountant, or from ERPNext as the oracle with its version named.
- Changing or deleting a line of an existing test needs a `Test change: <reason>` line in the pull request body that derives why the old value was wrong. "Matches the new output" is not a reason. Adding a new case beside the old one is always fine.
