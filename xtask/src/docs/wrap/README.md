# The page wrapper

Gives every page of the assembled docs site (`site/`) the same header, contents menu, styles and scripts. `assemble.rs` calls `wrap_site` once the blueprint, the reports and the site's own pages are copied; what the site looks like and why is in `docs/site/README.md`.

For each page, `wrap_site`:

- puts `erpcraft-theme.js` first in `<head>` (saved settings apply before the page paints) and ERPCraft's stylesheets last, after plasTeX's or Quarto's own (the fonts and the colour themes first, the corners after the chrome, then the page kind's own), then the deferred scripts (`erpcraft-page.js` for the contents menu, the scroll region and the Copy buttons, `erpcraft-settings-form.js` for the settings form, both first so they never wait for Motion; Motion and `erpcraft-motion.js` for the animations; `erpcraft-backdrop.js` for the Shimmer background);
- links each Lean name in the blueprint to its line in `erpcraft-spec` on GitHub, where leanblueprint would link to a doc-gen4 site ERPCraft does not have yet;
- removes the generators' own navigation (plasTeX's header, chapter list and previous/next arrows; the report has no contents list of its own, see `reports/_quarto.yml`);
- wraps the body in one header (the contents button, the wordmark, the site links and Settings) and, under it, one scroll region (`div.k-scroll`) holding a contents menu and one centred article column, the same markup on every page, so only the menu's entries change;
- on the landing page and the reports, adds a band of run facts under the article, read from `reports/results.json`.

A site put together without the blueprint (`cargo xtask docs --reports-only`) has no `blueprint/` folder: the header then has no Blueprint or Dependency graph link, and the landing page says the blueprint is not in this copy instead of listing its pages.

## Files

| File | What it holds |
|---|---|
| `mod.rs` | The module list; gives the rest of the crate `wrap_site` and `WrapError` |
| `site.rs` | `wrap_site`: reads the run facts, the blueprint's chapters and the Lean names, then wraps every `*.html` under `site/` in place |
| `page.rs` | One page: where it is in the site, its head, its body cut out and put back inside the header and the scroll region |
| `head.rs` | The theme script, stylesheets and deferred scripts added to `<head>`, in order; `assemble.rs` copies every `.css` and `.js` file of `docs/style/` and its `fonts/` and `vendor/` folders, so a new file there needs only its line here |
| `chrome.rs` | The header, the contents menu and its entries |
| `blueprint.rs` | Blueprint pages: the chapter list, plasTeX's navigation removed, the menu of chapters and theorems |
| `lean_links.rs` | Replaces leanblueprint's links to Lean names with links to their source lines |
| `lean_names.rs` | Finds the file and line of every Lean declaration in `erpcraft-spec`, reading the files as text |
| `report.rs` | Report pages: the menu made from the page's sections |
| `site_pages.rs` | The landing and settings pages: the menu from `nav.k-page-sections`, and the landing page without the blueprint |
| `facts.rs` | The run facts band, from `reports/results.json` |
| `html_text.rs` | A title's plain text from its HTML, and text escaped for HTML |
| `references.rs` | Reading character references (`&amp;`, `&#160;`) |
| `percent.rs` | Percent-decoding of a link's address |
| `scan.rs` | A cursor over text and searches for a pattern that starts with a fixed word: what regular expressions did in the Python wrapper |
| `files.rs` | Finding files under a folder, reading one with its line ends made `\n`, a path with `/` between its parts |
| `error.rs` | `WrapError`: what was wrong with a page or with the run facts |
| `fixtures/` | Test pages of each kind (`pages/`), the run facts for them (`results.json`), and their wrapped forms with the blueprint (`wrapped/`) and without (`wrapped-reports-only/`) |

## Decisions

- **Pages are read by their shape, not parsed.** They are generated HTML whose shape is known, so searching for the fixed words around each part is enough, with no HTML parser and no regular expression crate. A page that does not have the shape fails the build with its name (`XtaskError::Wrap`) instead of being left half-wrapped.
- **This replaced a Python script, byte for byte.** Until 2026-12-10 the wrapper was `docs/site/wrap-pages.py` with `lean_names.py`. The port was checked by building the site both ways from the same inputs, with and without the blueprint, and comparing every page; the pages in `fixtures/wrapped/` and `fixtures/wrapped-reports-only/` were written by the Python wrapper and are what `page.rs`'s tests compare against. `scan.rs` keeps the regular expressions' rules where they could show: matches are leftmost and never overlap, white space is Python's `\s`, a theorem's kind is the longest that fits.
- **Wrapped pages end their lines with `\n` on every system.** Pages are read with `\r\n` and `\r` made `\n` (Quarto writes `\r\n` on Windows) and written as they are, so the site is the same bytes on Linux and Windows. The Python wrapper wrote `\r\n` on Windows and `\n` on Linux.
- **It is stricter than the script in three places**, where matching Python exactly would have taken far more code than the pages need: a character reference in a title outside the common ones (`references.rs` lists them) stops the build, where Python's `html.unescape` knew all of HTML5's; a value in `results.json` that is neither text nor a whole number where a count is shown stops it, where Python would have printed `None` or a float; and files are taken in the same order on every system, where Python's order on Windows ignored case. None of them changes a page the site has today.
- **`serde_json` reads `reports/results.json`.** It is the wrapper's one dependency and was in the workspace already.
- **Lean files are read as text**, tracking `namespace`, `section` and `end` and skipping comments. A name that is not found stays plain code: the blueprint's own name check (`docs/blueprint/CheckDecls.lean`) is what proves the names exist.
