---
name: erpcraft-tests
description: "Use when writing, placing or running tests in ERPCraft: a regression test, a unit test, a property test, a differential (oracle) test against ERPNext, a database test against Postgres, or when CI fails a test you did not touch."
---

# Where tests go and how to run them

## Placement
- Unit tests sit next to the code (`#[cfg(test)] mod tests`) or in the crate's `tests/`; a regression test goes into its area's existing test file, never a new file named after the bug.
- Database tests run against a real Postgres (never a mock of it), each in its own database or transaction, so tests never share state or depend on order.
- Differential tests drive the reference ERPNext (`docs/reference-erpnext.md`) through its REST API and ERPCraft with the same transactions, and compare trial balance, stock valuation and aged receivables. A difference is either fixed or explained in the module's spec, with the ERPNext version named.
- Property tests (proptest) live with the code they exercise; the long runs go in the nightly job.

## Expected values
Never from ERPCraft's own output (`.claude/skills/erpcraft-ledger-rules/SKILL.md`): a hand-worked derivation, the accountant, or ERPNext as the oracle.

## A failing test needs its fix
A test that fails cannot merge without the fix in the same pull request. Never `#[ignore]` a test to get green, and never loosen a check.

## Running
```sh
cargo test --workspace
cargo clippy --workspace --all-targets
ERPCRAFT_PICTURES_DIR="$PWD/target/screen-pictures" cargo test -p erpcraft-ui --test pictures  # opt-in, Linux or WSL: draws the screens as PNGs (crates/erpcraft-ui/README.md)
```
- Tests are deterministic: no wall-clock timing, no network beyond the machine except the reference ERPNext in differential tests (a listener the test itself opens on loopback, on a port the system picks, is allowed), fixed seeds recorded on failure.
- Mark tests slower than about 5 s so they can be left out of quick runs.
