## Why

<!-- The motivation; link the issue (Closes #…) and the plan section. -->

## How it works

<!-- A Mermaid diagram for a flow, states or structure (```mermaid), a table for numbers. A change to the docs site or any UI always needs before and after screenshots here, at a desktop and a phone width. Delete this section only when the change is small and not visual. -->

## Test plan

<!-- How this was checked. -->

## Checklist

- [ ] Every new or changed source file has an SPDX header: `GPL-3.0-only` with Frappe's notice if ported from ERPNext, `AGPL-3.0-only` if written new
- [ ] Ported files list every ERPNext file they draw on
- [ ] Proof gates pass if this touches `erpcraft-ledger-kernel`, `erpcraft-spec` or posting code (Lean, Verus, Kani, proptest, TLC, `cargo deny`)
- [ ] Blueprint updated if a theorem or kernel function changed
- [ ] `docs/plan.md` updated if a decision changed
