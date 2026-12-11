# xtask

ERPCraft's task runner: tasks that take more than one command, written in Rust so they run the same on Linux and Windows. `cargo xtask <task>` runs it (the alias is in `.cargo/config.toml`). It is a workspace member for the lints and the lockfile, and nothing depends on it.

One task so far:

```sh
cargo xtask docs --serve
```

builds the docs site in `site/` and serves it at http://127.0.0.1:8000/erpcraft/. Its options and what the site holds are in `docs/site/README.md`.

## Files

| File | What it holds |
|---|---|
| `src/main.rs` | Picks the task from the command line and turns an error into a message and exit code 1 |
| `src/error.rs` | `XtaskError`: why a task stopped, with what to do about it |
| `src/output.rs` | Writing a line to the terminal |
| `src/docs/mod.rs` | The `docs` task's modules |
| `src/docs/run.rs` | The task from start to finish: options, tool check, builds, assembly, server |
| `src/docs/options.rs` | The task's command line and help text |
| `src/docs/tools.rs` | Checking that a program is installed, finding Git Bash, running a step |
| `src/docs/build.rs` | The two builds: `docs/blueprint/build.sh` and `quarto render reports`, and where the blueprint's TeX half runs |
| `src/docs/wsl.rs` | Finding a WSL distribution with TeX and leanblueprint, and the line that runs the TeX half there |
| `src/docs/assemble.rs` | Fills `docs/site/generated/` (the records from `wrap`, the blueprint's other files), has `site_build` build the site and copies it into `site/` |
| `src/docs/wrap/` | The record writer: turns every blueprint page and report into a record and a content fragment for the Astro build (its own `README.md` lists its files) |
| `src/docs/site_build.rs` | Runs npm in `docs/site/`: `npm ci` when the packages are missing or older than the lock file, then `npm run build` |
| `src/docs/serve.rs` | The web server for `site/`, under `/erpcraft/` as on GitHub Pages |

## Decisions

- **The server is written here, on the standard library, with no web framework.** It serves one folder of static files to one person on the same machine, so it needs a request line, a content type and a file; a dependency would add licences to review and build time to every `cargo xtask`. It listens on 127.0.0.1 only, answers GET and HEAD only, and gives nothing outside `site/`: a path with `..`, a backslash or a drive letter is refused, and so is a link that resolves outside the folder. It is not for the network and is not the ERP's server.
- **Nothing is cached** (`Cache-Control: no-store`), and `site/` is emptied rather than deleted, so a rebuild in another terminal shows on reload without restarting the server.
- **Every `reports/_output/*.html` becomes a page**, not a list of names, so a new report needs no change here.
- **The record writer is part of the task** (`src/docs/wrap/`). It reads the generated pages by their known shape with string searches, not an HTML parser, and uses one crate, `serde_json`, for `reports/results.json` and the records: the workspace has it already (`erpcraft-meta`), and a JSON reader written here would be more code to get wrong than the record writer has.
- **The pages are built with Astro, in the Lipian Labs website's shell** (`docs/site/`), so the docs and the website share one layout, top bar, settings panel and stylesheets and cannot drift apart. That makes Node.js a requirement of `cargo xtask docs`; the task checks for it first and names it if missing. `npm ci` runs only when `docs/site/node_modules` is missing or older than `package-lock.json`, so a rebuild does not reinstall every time.
- **The builds are the existing commands**, run in order. The blueprint build is a bash script, so on Windows it needs Git Bash on `PATH`; `--reports-only` is for machines without TeX and leanblueprint.
- **On Windows, TeX may live in WSL.** If `latexmk` or `plastex` is not on Windows' `PATH`, the TeX half of the blueprint build runs in the first WSL distribution that has them, on the same checkout, and everything else stays on Windows, where elan and Quarto are. Nothing is copied between the two.
- **bash is named by its full path on Windows.** Windows looks in its system folder before `PATH` for a program started by name, and the `bash.exe` there starts WSL's default distribution, so the task takes the first `bash.exe` on `PATH` outside the system folder.
- **CI runs `cargo xtask docs --assemble-only`** after its own build steps, which keep each tool's log for the run report, so the site is put together by the same code everywhere.
