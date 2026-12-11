# What the proofs cost: the Phase 0 spike

Written 2026-12-09, at the end of Phase 0 (tracking issue #1). The plan's "Proof cost" risk says the spike measures what proofs really cost before the layers above are committed to; this is that measurement.

## What was proven

Two of the plan's obligations, journal balance and allocation, in both proof layers. The two layers prove the same statements under slightly different conditions: Lean's integers are unbounded, while the kernel's `i128` arithmetic holds only within its limits (at most 10^6 postings, 10^24 minor units per amount, a total weight of 10^12), and refuses anything beyond them with a typed error.

| Theorem | Lean (`erpcraft-spec`) | Verus (`erpcraft-ledger-kernel`) |
|---|---|---|
| Journal balance: `post` accepts a journal exactly when every currency totals zero | `ERPCraft.journal_balance`, for any journal | `post`, for a journal within the limits; beyond them it refuses with `TooManyPostings` or `AmountTooLarge` |
| Posting keeps the journal it was given | `ERPCraft.post_keeps_journal` | `post` |
| Allocation adds up to exactly the total | `ERPCraft.allocate_sum`, when the weights total more than zero | `allocate`, for an accepted allocation (weights totalling more than zero, inputs within the limits) |
| Each allocated part is within one smallest unit of its exact share | `ERPCraft.allocate_within_one_unit`, when the weights total more than zero | `allocate`, for an accepted allocation |

Lean: no `sorry` and no axiom of our own; `#print axioms` lists only `propext`, `Quot.sound` and `Classical.choice`. Verus: 51 verified, 0 errors. The blueprint names 22 Lean declarations and checks that each one exists. Kani, proptest and TLA+ were not started, so their cost is still unmeasured.

## How much proof per line of code

The Verus files, split by line: running code (functions, types, constants), proof (spec and proof functions, `requires`/`ensures`/`invariant`/`decreases` clauses, `assert` and `proof` blocks), and comments or blank lines. The split is by a script over the source, so read it as an estimate to within a few lines.

| File | Running code | Proof | Comments, blank | Proof per line of code |
|---|---|---|---|---|
| `journal.rs` (`post`) | 81 | 108 | 55 | 1.3 |
| `allocation.rs` (`allocate`) | 79 | 205 | 48 | 2.6 |
| Both verified files | 160 | 313 | 103 | 2.0 |
| `currency.rs` (ISO 4217 table, not verified) | 206 | 0 | 24 | — |

So in Verus a verified function carries about two lines of proof for each line of code, and more where the arithmetic is the point (allocation's rounding bound needed most of its 205 lines).

The Lean model, split the same way: theorems and lemmas count as proof, definitions (`def`, `structure`, `abbrev`) as the model, and comments and blank lines apart.

| File | Model | Proof | Comments, blank |
|---|---|---|---|
| `Journal.lean` | 24 | 51 | 37 |
| `Allocation.lean` | 16 | 46 | 35 |
| Both | 40 | 97 | 72 |

On top of those come 43 lines of worked examples Lean evaluates and a 42-line axiom audit, counted in neither. Altogether, about 160 lines of verified Rust needed about 410 lines of proof across the two layers (313 in Verus, 97 in Lean).

## How long verification takes

Measured on the CI run for #38 (GitHub-hosted runners) and locally on a 21-thread Windows PC:

| Step | CI | Local |
|---|---|---|
| Verus: verify the kernel (`cargo verus verify`) | 114 s, plus 15 s to install Verus | 46 s wall, of which 27 s verification and 18 s SMT across threads |
| Lean: build and check every proof (`lake build`) | 34 s, including the toolchain | 2 s once the toolchain is installed |
| Blueprint: build it and check its names | 4 s, after 100 s installing TeX and elan | — |
| For comparison: `cargo test` on Linux | 3 s | — |

Verification sets how long a CI run takes. The Verus job (2 min 35 s) is the slowest of the jobs that run side by side, and the blueprint job (2 min 27 s) waits for it, because the run report reads the Verus log. So a full run took 5 min 11 s, about two and a half minutes of it for Verus and two and a half for the blueprint, most of that installing TeX and elan. No proof needed a raised resource limit (`rlimit`) or a timeout change.

## How long it took to write

All seven deliverables (#2–#8) were filed at 15:11 UTC on 2026-12-09 and closed the same day, with several changes worked on in parallel. The times are elapsed time from the first commit to the merge, so they include waiting for stacked changes, CI and review, not only writing.

| Deliverable | Pull request | First commit → merged | Lines added | Lines added per elapsed hour | Commits of its own | Reviews |
|---|---|---|---|---|---|---|
| Lean model (#4), proven | #25 | 15:58 → 17:06 (1 h 08) | 393 | about 350 | 2 | 2 |
| Verus kernel (#5), proven | #26 | 16:13 → 17:46 (1 h 33) | 1,134 | about 730 | 4 | 7 |
| Postgres balance trigger (#6), tested | #31 | 17:05 → 17:28 (0 h 23) | 1,991 | about 5,200 | 4 | 0 |
| Record-type engine (#7), tested | #32 | 17:06 → 17:53 (0 h 47) | 2,875 | about 3,700 | 5 | 5 |
| Blueprint and first run report (#8) | #33 | 17:17 → 19:03 (1 h 46) | 3,477 | about 2,000 | 24 | 13 |

Each proven deliverable took one and a half to four times as long as a tested one while being a seventh to a half of its size: proven changes added five to fifteen times fewer lines per elapsed hour than tested ones. Elapsed time starts at the first commit, so it leaves out work before it and includes CI, review and waiting for stacked changes; read the ratio as a rough measure of pace, not of writing speed alone. The blueprint, which ties the two proof layers together and reports on them, took longest of all. The writing was machine-assisted, so a person working alone would take longer in every row; the ratio between proven and tested work is the number to carry forward. Lines added include tests, docs and CI, so they measure the size of each change only roughly.

## Where the cost went

- **Deciding the statement.** Both layers state the same four theorems with the same names, and each error clause had to say exactly when that error happens: `post` has one for every error (`Unbalanced` only when the journal truly does not balance, `TooManyPostings` and `AmountTooLarge` only when a limit is broken), while `allocate` has one only for `NoWeight` and promises acceptance for every input within its limits. Once the statements were fixed, no review finding said a proof was wrong: the findings on #26 were about speed, tying the kernel to its Lean theorems, and the missing ISO 4217 table, all things the proofs do not cover.
- **Limits are part of the spec.** Proving there is no overflow forced explicit limits: at most 10^6 postings, 10^24 minor units per amount and a total weight of 10^12. Beyond them the kernel refuses with a typed error. Each limit is a decision the tests alone would never have forced.
- **Changing proven code means re-proving it.** Review found that `post` summed the journal once per posting, 10^12 steps for a million postings. The one-pass rewrite (commit "total each currency once when posting") changed 70 lines and had to re-establish the same `ensures` with new loop invariants. Proofs say the answer is right, not that it is fast.
- **Toolchain upkeep.** Verus pins its own Rust toolchain and `vstd` to an exact release, CI installs both, and the kernel allows four clippy lints so the code keeps the forms Verus reasons about. The Lean model uses core Lean only (no Mathlib), which is why it builds in seconds.
- **Keeping the layers in step.** The blueprint's name check (22 of 22 found) only proves that every Lean declaration and kernel function it names exists; it does not compare a Lean statement with a Verus `ensures` clause, so a changed clause could pass it while saying something different. What keeps the layers in step is review on every kernel pull request, with the shared theorem names and the report's side-by-side statements to read from. That machinery is most of #33's 24 commits.

## What it means for the layers above

- The cost is real but bounded: about two lines of Verus proof per line of verified code (about 2.6 counting the Lean proofs too), about five minutes per CI run (Verus, then the blueprint), and five to fifteen times fewer lines per elapsed hour than tested code, for a kernel that stays small. That supports the plan's rule: prove the kernel, test the rest.
- Keep the verified kernel pure and small. Every function in it carries the 2:1 Verus proof cost and the re-proof cost when it changes; the Postgres trigger and the record-type engine show how much faster tested code moves.
- Expect arithmetic-heavy obligations (allocation, rounding, stock valuation, depreciation schedules) to cost the most, near allocation's 2.6 lines of proof per line, and plain bookkeeping invariants nearer journal balance's 1.3.
- Budget for the parts not measured here: Kani starts in Phase 1 with numbering series (the plan's "Bounded checking and property tests"), and proptest properties and TLA+ models with the ledger obligations of Phase 2 and later. Measure their cost the same way when they land.
- Performance needs its own checks: review, not proof, found both quadratic paths (in `post`, fixed, and in the per-row Postgres trigger, still open).

## How the numbers were taken

- Line counts: a script over `crates/erpcraft-ledger-kernel/src/*.rs` at commit `070aa8a` that counts whole `spec fn` and `proof fn` items, `proof` and `assert ... by` blocks, single `assert` lines and contract clauses as proof, and the rest of the code as running code. For `erpcraft-spec/ERPCraftSpec/{Journal,Allocation}.lean`, a script that counts each top-level `theorem` or `lemma` as proof and each `def`, `structure` or `abbrev` as model, with doc comments, comments and blank lines apart.
- CI times: the job steps of run 48400953655 (`gh api .../actions/runs/48400953655/jobs`).
- Local times: `cargo verus verify -- --time` in `crates/erpcraft-ledger-kernel` (Verus 0.2026.12.06.d8ac11a) and `lake build` in `erpcraft-spec` (Lean 4.36.0).
- Elapsed times, lines added, commits and reviews: `gh pr view` and the pull requests' own commit lists. Commits that came in from the stacked base, and merge commits, are not counted. Reviews counts every submitted review, CodeRabbit's and the owner's replies alike.
