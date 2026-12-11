# Run reports

What the proof tools showed on a run, as a Quarto report: each layer (Lean, Verus, unit tests, Kani, proptest) and each theorem of the blueprint with its status and source.

`kani-money-proofs.qmd` is a second page, a study of one problem rather than a run (see Files).

`collect-results.py` reads the tools' logs and writes `results.json`; `run-report.qmd` renders that file and nothing else. The committed `results.json` is from a local run (date, commit and tool versions inside); CI writes a fresh one on every run, keeps it with the logs as the `proof-results` artifact and the rendered report, inside the docs site, as `docs-site`. The report's "The statements, as written" copies the Lean statements and the kernel's `ensures` clauses from the sources at render time. The commands are at the end of the report.

The rendered `_output/run-report.html` has Bootstrap's look only: `cargo xtask docs` puts every rendered report in the docs site, where it gets ERPCraft's header, contents sidebar, themes and code colours (see `docs/site/README.md`).

## Files

| File | What it holds |
|---|---|
| `collect-results.py` | Turns the tools' logs into `results.json` (Python 3, standard library) |
| `results.json` | The results of the last run committed |
| `run-report.qmd` | The report |
| `kani-money-proofs.qmd` | A study, not a run: why the first Kani proofs of money as text (#59) were slow, each attempt with its time, and what they cost now |
| `kani-money-proofs.json` | That study's measurements, recorded by hand from the Kani logs of the runs it names; its charts are drawn from this file |
| `_quarto.yml` | The Quarto project: HTML, written to `_output/` (never committed); no contents list or page grid of its own |
| `erpcraft.scss` | Gives Bootstrap the Paper theme's colours, square corners and the reading fonts |
