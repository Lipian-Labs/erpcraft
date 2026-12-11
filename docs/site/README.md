# Docs site

The blueprint and the proof run report as one site, with the same header and contents menu on every page.

```sh
cargo xtask docs --serve
```

Then open http://127.0.0.1:8000/. That one command builds the blueprint (`docs/blueprint/build.sh`), renders the reports (`quarto render reports`), puts the site together in `site/` and serves it until Ctrl-C. It checks for the programs it needs first and names the one that is missing.

| Option | What it does |
|---|---|
| `--reports-only` | Leaves the blueprint out, for a machine without TeX and leanblueprint (Windows outside WSL): the reports and the landing and settings pages, with a note on the landing page in place of the blueprint's list |
| `--assemble-only` | Builds nothing: puts `site/` together from the blueprint and reports built before. CI uses it after its own build steps |
| `--serve` | Serves `site/` on 127.0.0.1 only, never cached, so a rebuild in another terminal shows on reload |
| `--port N` | The port to serve on (default 8000) |

Putting the site together needs no program but the task itself: the page wrapper is part of it. `QUARTO_PYTHON` names the Python 3 Quarto runs the reports with, which needs `nbclient`, `nbformat` and `ipykernel`. On Windows the blueprint build also needs Git Bash on `PATH`.

### Windows with TeX in WSL

TeX and leanblueprint are easier to install in a WSL distribution than on Windows. When `latexmk` or `plastex` is not on Windows' `PATH`, the task looks for a distribution that has them and runs the blueprint's TeX half there (`docs/blueprint/build.sh tex`, on the same checkout through `/mnt/c`), then the name checks, Quarto and the rest on Windows. In the distribution, once:

```sh
sudo apt-get install -y latexmk texlive-latex-recommended texlive-latex-extra texlive-fonts-recommended texlive-science lmodern graphviz libgraphviz-dev python3-venv
python3 -m venv ~/.venvs/erpcraft-docs
~/.venvs/erpcraft-docs/bin/pip install leanblueprint==0.0.20
```

The task puts `~/.venvs/erpcraft-docs/bin` ahead of the distribution's `PATH`. It tries every distribution `wsl --list` names and takes the first with the tools; `ERPCRAFT_WSL_DISTRO` names one instead.

Serve it over HTTP: on `file://` browsers block the dependency graph's WebAssembly. `site/` is never committed; CI keeps it as the `docs-site` artifact, and on every push to `develop` publishes it to GitHub Pages at <https://lipian-labs.github.io/erpcraft/> (`docs/ci.md`). This server stands in until the ERP app serves its own documentation.

## Pages

| Path in `site/` | Page |
|---|---|
| `index.html` | Landing page: every page with one line each, and the last proof run's facts |
| `blueprint/index.html` | Blueprint overview: title page and chapters |
| `blueprint/sect0001.html` | What is proven, and where |
| `blueprint/sect0002.html` | Journal balance |
| `blueprint/sect0003.html` | Allocation |
| `blueprint/dep_graph_document.html` | Dependency graph |
| `blueprint/print.pdf` | The blueprint as PDF |
| `report/*.html` | Every report Quarto rendered from `reports/`; `run-report.html` is the proof run report and `kani-money-proofs.html` the study of the Kani money proofs |
| `settings.html` | Settings |

Every link is relative, so the folder works from any web server or subfolder.

## Files

| File | What it holds |
|---|---|
| `index.html` | The landing page's content |
| `settings.html` | The settings page's content; `erpcraft-settings-form.js` builds the form from `erpcraft-theme.js`'s table |

The code that copies the blueprint, PDF, reports, styles and these pages into `site/`, wraps every page and serves the result is the `xtask` crate (`xtask/README.md`). The page wrapper is its `src/docs/wrap/` folder (`xtask/src/docs/wrap/README.md`): it gives every page the shared header, the scroll region under it with the contents menu and the article, the theme script and the styles, and the run facts band on the landing page and the report.

## How it works

The page wrapper runs after plasTeX and Quarto, on their finished HTML: it removes their own navigation (plasTeX's header, chapter list and previous/next arrows; the report is rendered with no contents list or page grid), and wraps each body in the same header and, under it, a scroll region (`div.k-scroll`) with a contents menu (blueprint chapters with the current chapter's theorems; the report's sections; the landing and settings pages' own list) and one centred article column. Wrapping the finished pages, rather than a plasTeX template plus a Quarto include, gives both generators byte-identical chrome from one place.

The header is the Lipian Labs website's top bar: the page's own colour with one line under it, the Contents button at the left edge, the wordmark and the site links in the font set's display face (Home, Blueprint, Dependency graph, Proof run report, the current one marked) and Settings at the far right. It is one row from 600px wide, with the short labels "Graph" and "Report" below 1000px, and two rows on phones (button, wordmark and Settings; then the links), so it never scrolls sideways. It never scrolls away either: the page scrolls in the region under it, so the page's scrollbar starts below the header (`erpcraft-scroll.css`; without JavaScript the document scrolls under a sticky header instead). Links to a section, "Skip to content", the scrolling keys and Back and Forward work as on a page that scrolls as a whole; the last two with help from `erpcraft-page.js`.

The contents menu starts closed on every page. The Contents button opens it over the left edge at a fixed position and width, a solid panel, so opening it never moves the article; the button, the menu's Close button and Escape close it, and following one of its links closes it on screens narrower than 1280px. Settings has "Contents open by default" (default: no).

In the blueprint, each Lean name links to the line that declares it in `erpcraft-spec` on GitHub (`blob/develop`). leanblueprint would link to a doc-gen4 site, which ERPCraft does not have yet (`docs/blueprint/src/web.tex`), so the wrapper replaces those links; its `lean_names.rs` reads the Lean files as text at build time, tracking `namespace`/`end` and skipping comments, to map each full name to its file and line. A name it cannot find is shown as plain code, unlinked.

On the landing page and the report, a full-width band under the article, at the end of the scroll region, lists the last proof run's facts as chips (theorems, each layer's result, the run date). The wrapper reads them from `reports/results.json`, so nothing in the band is typed by hand.

Settings (`settings.html`) is the only place to change how the site looks. It offers the website's settings that make sense on pages people read, in the website's panel style, and keeps the docs site's own:

| Setting | Choices (the first is the default) | Attribute on `<html>` |
|---|---|---|
| Colour theme | Dark, Light, Paper, Crimson, Mint, Mono, Auto (Dark or Light, as the device) | `data-theme` |
| Font set | Pixel, Techno, Wide, Orbital, Zen, Ace | `data-fonts` |
| Text font | The font set's, Atkinson Hyperlegible, IBM Plex Sans, IBM Plex Serif, System UI | `data-text-font` |
| Code font | IBM Plex Mono, JetBrains Mono, system monospace | `data-code-font` |
| Text size | Medium, Small, Large | `data-text-size` |
| Width | Wide (up to 1376px), Narrow (960px), Full | `data-width` |
| Corners | Cut, Square | `data-corners` |
| Background | Grid, Shimmer, Off | `data-backdrop` |
| Background motion | Off, Drift, Sweep | `data-ambient` |
| Contents open by default | No, Yes | `data-contents` (this page only) |

The website's 3D model, Image background, Pointer effects and layouts are left out: they belong to a landing page. What each theme and setting does is in `docs/style/README.md`.

The settings are kept in `localStorage` under `erpcraft.docs.settings`, as one object with `"v": 2`, and applied by `erpcraft-theme.js` from `<head>`, before the page paints, so a reload never flashes another theme. A stored value that is not one of a setting's choices is that setting's default. Settings stored by the earlier docs site (no `v`) are migrated once: System becomes Auto, Light becomes Paper, High-vis becomes Light, Dark stays; Comfortable becomes Narrow; the old Font becomes Text font (IBM Plex Sans, the old default, becomes the font set's); background squares On becomes Shimmer. Without JavaScript the pages use the defaults (Dark, Pixel with IBM Plex Mono for code, medium text, Wide, cut corners, Grid, no motion), the contents sit in the page above the article, and code blocks have no Copy button.

The styles and scripts are in `docs/style/` (see its README).
