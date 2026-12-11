# Blueprint

The mathematics behind ERPCraft's books, in LaTeX: each theorem of the Lean model (`erpcraft-spec/`) stated in notation and in plain words, with the idea of its proof, the Lean declaration that proves it and the kernel function (`erpcraft-ledger-kernel`) whose Verus `ensures` clause carries it. Built with [leanblueprint](https://github.com/PatrickMassot/leanblueprint) into a PDF and an HTML site with a dependency graph.

```sh
pip install leanblueprint
docs/blueprint/build.sh
```

`build.sh tex` builds only the PDF and the HTML, and `build.sh check` only the name checks: `cargo xtask docs` uses the two halves on a Windows machine whose TeX is in WSL (`docs/site/README.md`). The build needs `latexmk` and `pdflatex`, Graphviz, and elan. It writes `print/print.pdf` and `web/index.html` (neither is committed) and fails when the blueprint names a Lean declaration or a kernel function that does not exist. `web/` is plasTeX's plain HTML: the styled pages, with ERPCraft's header, contents sidebar and themes, are made by `cargo xtask docs`, which builds the blueprint, renders the reports and puts the blueprint and the run report together in `site/` (see `docs/site/README.md`).

## Files

| File | What it holds |
|---|---|
| `src/content.tex` | The definitions, lemmas and theorems: journal balance and allocation |
| `src/print.tex`, `src/web.tex` | The PDF and HTML preambles |
| `src/macros/` | Macros for both outputs (`common.tex`) and for each one |
| `src/latexmkrc`, `src/plastex.cfg` | Settings for `latexmk` (PDF) and plasTeX (HTML) |
| `lakefile.toml`, `lean-toolchain` | A Lake project that requires `erpcraft-spec` by path |
| `ERPCraftBlueprint.lean` | Imports the whole model for the name check |
| `CheckDecls.lean` | `lake exe checkdecls lean_decls`: fails on a Lean name that does not exist |
| `check-kernel-names.sh` | Fails on a `\kernel{...}` that is not a `pub fn` of the kernel |
| `build.sh` | PDF, HTML, then both name checks |

`src/macros/web.tex` also sets the dependency graph's colours (the site's blues, black labels; the graph sits on a light card in every theme, the theme's own light colour).

## Decisions

- The blueprint's Lean side is its own Lake project so `erpcraft-spec` stays core-only with no dependencies.
- leanblueprint's own `checkdecls` package fails on Lean 4.36 ("invalid environment extension 'Lake.packageAttr' has already been used": it loads the Lake workspace in-process), so `CheckDecls.lean` does the same check by importing the model directly.
- leanblueprint's `leanblueprint pdf|web|checkdecls` commands expect `blueprint/` and a lakefile at the repository root, so `build.sh` runs the commands they wrap (`latexmk`, `plastex`, `lake exe checkdecls`) from here instead.
- The PDF uses `pdflatex`, which needs only the common TeX Live packages.
- The blueprint has no code listings: the Lean statements and the kernel's `ensures` clauses are shown, syntax-coloured, in the run report's "The statements, as written", copied from the sources at render time so they cannot drift.
