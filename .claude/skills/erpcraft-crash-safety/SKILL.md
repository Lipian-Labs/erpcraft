---
name: erpcraft-crash-safety
description: "Use when writing or reviewing non-test Rust in ERPCraft, handling API requests, imports, files or any outside input, or investigating a crash or a 500. A crash in an ERP loses someone's transaction, so this outranks feature work."
---

# Never crash

People trust ERPCraft with their books. A panic in the server drops a request half-done; in the desktop app it loses typed work. This outranks feature work.

## In non-test code
- No `unwrap()`, `expect()`, `panic!`, `todo!`, `unimplemented!`, `unreachable!`, slice indexing, unchecked arithmetic or float arithmetic. All are denied in `[workspace.lints]` (`Cargo.toml`); `clippy.toml` allows the panicking ones in tests only. CI runs clippy with `-D warnings`.
- `unsafe_code = "forbid"`. There is no exception yet; adding one needs a written reason in the crate's README and the owner's yes.
- Errors are typed: each crate has its error enum (`thiserror`), `Result<T, E>` and `?`. Wrap a lower error with context and keep it as the source. An unfinished feature returns an error ("not supported yet: ..."), never a panic.
- Money and quantities use checked operations (`checked_add`, `checked_mul`) that return an error on overflow; the kernel proves it never overflows, everything else checks.
- Never swallow an error (`let _ =`, an empty `match` arm, `.ok()` dropped): handle it or return it.

## Outside input is hostile
- API requests, CSV and bank-file imports, uploaded attachments, data from ERPNext or another ERP: validate at the boundary with typed parsing, cap sizes, counts and nesting, and refuse with a clear reason.
- `get()` instead of `[i]`; never trust a length, an index or a count from outside.
- Database work goes through `sqlx` with bound parameters, never string-built SQL.
- Error replies to users say what happened and what to do; they never carry stack traces, SQL or internal paths. The full chain goes to the log, once, where the error is finally handled.

## Writes that must not half-happen
- Everything a posting changes commits in one database transaction (`SERIALIZABLE`, retried), or nothing does. Postgres refuses unbalanced journals as the last line (`docs/plan.md`, layer 5).
- Files are written to a temporary file, flushed and renamed in one step.

## Proving a crash fix
Every crash fix lands with a regression test that fails without the fix, in the area's existing test file (`.claude/skills/erpcraft-tests/SKILL.md`).
