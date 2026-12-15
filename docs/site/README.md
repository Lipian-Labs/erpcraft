# Docs site

The blueprint and the proof reports as one site, in the Lipian Labs website's shell: the same layout, top bar, settings panel, themes, fonts and effects as https://lipian-labs.github.io/, imported from the website's repository rather than copied, so the two cannot drift apart. This folder is an Astro project; `cargo xtask docs` builds it.

```sh
cargo xtask docs --serve
```

Then open http://127.0.0.1:8000/erpcraft/. That one command builds the blueprint (`docs/blueprint/build.sh`), renders the reports (`quarto render reports`), writes a record of every page into `generated/`, builds the site with Astro, copies it to `site/` and serves it until Ctrl-C. It checks for the programs it needs first and names the one that is missing.

| Option | What it does |
|---|---|
| `--reports-only` | Leaves the blueprint out, for a machine without TeX and leanblueprint (Windows outside WSL): the reports and the landing page, with a note on the landing page in place of the blueprint's list |
| `--assemble-only` | Runs neither the blueprint build nor Quarto: builds the pages from what they made before. CI uses it after its own build steps |
| `--serve` | Serves `site/` on 127.0.0.1 only, under `/erpcraft/` as GitHub Pages does, never cached, so a rebuild in another terminal shows on reload |
| `--port N` | The port to serve on (default 8000) |

The Astro build needs Node.js 22.23.4 or later (what the locked Astro asks for; `cargo xtask docs` checks it before it builds anything), with npm. The task runs `npm ci` here when `node_modules` is missing or older than `package-lock.json`, then `npm run build`. `QUARTO_PYTHON` names the Python 3 Quarto runs the reports with, which needs `nbclient`, `nbformat` and `ipykernel`. On Windows the blueprint build also needs Git Bash on `PATH`.

### Windows with TeX in WSL

TeX and leanblueprint are easier to install in a WSL distribution than on Windows. When `latexmk` or `plastex` is not on Windows' `PATH`, the task looks for a distribution that has them and runs the blueprint's TeX half there (`docs/blueprint/build.sh tex`, on the same checkout through `/mnt/c`), then the name checks, Quarto and the rest on Windows. In the distribution, once:

```sh
sudo apt-get install -y latexmk texlive-latex-recommended texlive-latex-extra texlive-fonts-recommended texlive-science lmodern graphviz libgraphviz-dev python3-venv
python3 -m venv ~/.venvs/erpcraft-docs
~/.venvs/erpcraft-docs/bin/pip install leanblueprint==0.0.20
```

The task puts `~/.venvs/erpcraft-docs/bin` ahead of the distribution's `PATH`. It tries every distribution `wsl --list` names and takes the first with the tools; `ERPCRAFT_WSL_DISTRO` names one instead.

Serve it over HTTP: on `file://` browsers block the dependency graph's WebAssembly, and the site's addresses start with `/erpcraft/`. `site/` is never committed; CI keeps it as the `docs-site` artifact, and publishes it to GitHub Pages at <https://lipian-labs.github.io/erpcraft/> when a push to `develop` changes what it is made of (`docs/ci.md`). This server stands in until the ERP app serves its own documentation.

## Pages

| Path under `/erpcraft/` | Page |
|---|---|
| `index.html` | Landing page: every page with one line each, and the last proof run's facts |
| `blueprint/index.html` | Blueprint overview: title page and chapters |
| `blueprint/sect0001.html` | What is proven, and where |
| `blueprint/sect0002.html` | Journal balance |
| `blueprint/sect0003.html` | Allocation |
| `blueprint/dep_graph_document.html` | Dependency graph |
| `blueprint/print.pdf` | The blueprint as PDF |
| `report/*.html` | Every report Quarto rendered from `reports/`; `run-report.html` is the proof run report and `kani-money-proofs.html` the study of the Kani money proofs |
| `licences.txt` | The licences of the shell, the libraries and the fonts the site carries |

Each page keeps the address its generator gave it, so the links plasTeX and Quarto wrote between pages work unchanged.

## Files

| File | What it holds |
|---|---|
| `package.json` | The project: Astro, the website's shell (`lipian-labs-website`, pinned to a commit of the website's repository, by the address of that commit's tarball: a `github:` dependency is recorded in the lock file as an SSH address, which CI cannot fetch), Motion; the versions are the website's |
| `package-lock.json` | npm's lock file, made with `npm install` and committed |
| `astro.config.mjs` | Static output for `https://lipian-labs.github.io/erpcraft/`; pages as `name.html`; the public files from `generated/public/` |
| `tsconfig.json` | Astro's strict TypeScript settings |
| `.gitignore` | `node_modules/`, `dist/`, `.astro/` and `generated/` |
| `src/data/settings.ts` | The docs' settings: the website's, with the backgrounds the docs offer and the Code font setting |
| `src/data/nav.ts` | The top bar's brand and links |
| `src/data/records.ts` | Reads the records and content `cargo xtask docs` wrote into `generated/`; their types |
| `src/layouts/Docs.astro` | Every page: the website's `Base` layout, `Header` and `SettingsPanel`, the contents menu, the article, the facts band and the footer |
| `src/components/Contents.astro`, `ContentsEntry.astro` | The contents menu and its entries |
| `src/components/Facts.astro` | The run facts band |
| `src/components/DocsScripts.astro` | The page's scripts, bundled: the website's animation, `effects.ts`, `article.ts` |
| `src/scripts/effects.ts` | The background and pointer effects the docs offer, through the website's `follow()` |
| `src/scripts/article.ts` | The contents menu on narrow windows, the section being read, the page's place on Back and Forward, Lean highlighting, Copy buttons |
| `src/pages/index.astro` | The landing page |
| `src/pages/[...slug].astro` | Every blueprint page and report, from its record |
| `src/pages/licences.txt.ts` | `licences.txt`, read at build time from the packages and `docs/style/fonts/` |
| `generated/` | Written by `cargo xtask docs` on every build, never committed (`xtask/src/docs/wrap/README.md` describes it) |

The content's styles are ERPCraft's, in `docs/style/` (see its README); `Docs.astro` imports them after the shell's. The code that fills `generated/` and runs the build is the `xtask` crate (`xtask/README.md`).

## How it works

plasTeX and Quarto still write the blueprint and the reports. `cargo xtask docs` then reads their finished pages and writes, for each, its content (the body without the generator's own navigation: plasTeX's header, chapter list and previous/next arrows; the reports' scripts) and a small JSON record: the title, the address, the contents menu's entries, the current top bar link, and the stylesheets and scripts plasTeX's head needs. The blueprint's other files (its scripts, the graph's WebAssembly, images) and the PDF go to `generated/public/`, which Astro copies as they are. Astro then renders every record in `Docs.astro`, so both generators' pages get the same shell from one place.

The top bar is the website's, with the ERPCraft wordmark and the docs' links: Home, Blueprint, Dependency graph, Proof run report (the current one marked; "Graph" and "Report" on narrow windows), Lipian Labs, and Settings. A site put together with `--reports-only` has no Blueprint or Dependency graph link.

The contents menu sits beside the article on a window 1024px wide or more, and folded above it on a narrower one, where following one of its links folds it again. Without JavaScript it stays open. On the blueprint it lists the chapters, with the current chapter's theorems under it; on a report, the report's sections.

In the blueprint, each Lean name links to the line that declares it in `erpcraft-spec` on GitHub (`blob/develop`). leanblueprint would link to a doc-gen4 site, which ERPCraft does not have yet (`docs/blueprint/src/web.tex`), so the record writer replaces those links. A name it cannot find is shown as plain code, unlinked.

On the landing page and the reports, a band under the article lists the last proof run's facts (theorems, each layer's result, the run date), read from `reports/results.json`, so nothing in it is typed by hand.

## Settings

The Settings button in the top bar opens the website's settings panel. The settings both sites share are stored under the same `localStorage` keys, so a choice made on one applies on the other (both are on `lipian-labs.github.io`):

| Setting | Choices (default first) |
|---|---|
| Colour theme | Frost, Dark, Light, Paper, Crimson, Mint, Mono, Frost dark, Blush, Blush dark, Chalk, Auto |
| Layout | Simple, HUD |
| Width | Wide, Narrow, Full |
| Background | Grid, Shimmer, Off |
| Background motion | Drift, Off, Sweep, Blocks, Lines |
| Pointer | All, Off, Spotlight, Tilt, Parallax |
| Corners | Cut, Square |
| Code font (docs only) | IBM Plex Mono, JetBrains Mono, System |

The font set is Ace on both sites, with no choice shown. The website's 3D backgrounds and its Image background are left out of the docs: they are drawn in the website's hero, which a docs page has not. Grid shows only in the HUD layout, as on the website, so with the defaults (Simple) the page ground is plain. The Code font is kept under `erpcraft-docs-code-font`. The settings the earlier docs site had of its own (Text font, Text size, Contents open by default) are gone, and what it stored under `erpcraft.docs.settings` is no longer read.

How the docs' content is styled within the shell is in `docs/style/README.md`; the shell's own settings and effects are described in the website's README.
