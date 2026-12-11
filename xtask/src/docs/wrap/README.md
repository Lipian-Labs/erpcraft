# The record writer

Turns every page plasTeX and Quarto wrote into what the docs site's Astro build (`docs/site/`) reads: the page's content and a record of what goes around it. `assemble.rs` calls `write_records` once the blueprint's other files are copied; what the site looks like and why is in `docs/site/README.md`. The folder is still called `wrap/` from when it wrapped the pages itself.

It writes into `docs/site/generated/` (never committed, emptied on every build):

| File | What it holds |
|---|---|
| `pages/<route>.html` | The page's content: its body, without the generator's own navigation |
| `pages/<route>.json` | Its record: title, route, kind, header link, contents menu, head items, width, facts band |
| `public/<route>.head-<n>.js` | A script plasTeX wrote in the page's head (MathJax's configuration), moved to a file of its own |
| `site.json` | Whether the site has the blueprint, and the last proof run's facts |

The route is the page's path without `.html` (`blueprint/sect0001`, `report/run-report`), so the built page keeps the address its generator gave it and its relative links work. A record looks like this:

```json
{
  "title": "Journal balance",
  "route": "blueprint/sect0001",
  "kind": "blueprint",
  "nav": "blueprint",
  "contents": {
    "title": "Blueprint",
    "entries": [
      { "href": "index.html", "number": null, "label": "Overview", "current": false, "children": [] },
      { "href": "sect0001.html", "number": "1", "label": "Journal balance", "current": true, "children": [
        { "href": "#def:posting", "number": "1", "label": "Posting & journal", "current": false, "children": [] }
      ] }
    ]
  },
  "head": [{ "stylesheet": "styles/blueprint.css" }, { "script": "sect0001.head-1.js" }],
  "wide": false,
  "facts": false
}
```

Labels and titles are plain text: the site escapes them. The shapes are those of `docs/site/src/data/records.ts`; change the two together.

For each page, `write_records`:

- links each Lean name in the blueprint to its line in `erpcraft-spec` on GitHub, where leanblueprint would link to a doc-gen4 site ERPCraft does not have yet;
- removes the generators' own navigation (plasTeX's header, chapter list and previous/next arrows) and, from the reports, their scripts (Quarto's, for Bootstrap's widgets, which the site does not load); the report has no contents list of its own, see `reports/_quarto.yml`;
- makes the contents menu: the blueprint's chapters with the current chapter's theorems, or the report's sections;
- keeps of a blueprint page's head the stylesheets and scripts plasTeX put there, except plasTeX's colour theme (`styles/theme-*.css`) and the graph page's stylesheet (`styles/dep_graph.css`), which restyle the whole document, the site's top bar included; `docs/style/erpcraft-blueprint.css` has what of them the pages need.

A site put together without the blueprint (`cargo xtask docs --reports-only`) has no blueprint records, and `site.json` says so: the header then has no Blueprint or Dependency graph link, and the landing page says the blueprint is not in this copy instead of listing its pages.

## Files

| File | What it holds |
|---|---|
| `mod.rs` | The module list; gives the rest of the crate `write_records`, `Sources` and `WrapError` |
| `site.rs` | `write_records`: reads the run facts, the blueprint's chapters and the Lean names, then writes every page's record and content, and `site.json` |
| `page.rs` | One page: where it is in the site, its title, its body, and its record |
| `contents.rs` | The contents menu and its entries, as the record carries them |
| `head.rs` | What of a blueprint page's head the site keeps, and the scripts moved out of it |
| `blueprint.rs` | Blueprint pages: the chapter list, plasTeX's navigation removed, the menu of chapters and theorems |
| `lean_links.rs` | Replaces leanblueprint's links to Lean names with links to their source lines |
| `lean_names.rs` | Finds the file and line of every Lean declaration in `erpcraft-spec`, reading the files as text |
| `report.rs` | Report pages: the menu made from the page's sections, and the page without its scripts |
| `facts.rs` | The run facts, from `reports/results.json` |
| `html_text.rs` | A title's plain text from its HTML, and text escaped for HTML |
| `references.rs` | Reading character references (`&amp;`, `&#160;`) |
| `percent.rs` | Percent-decoding of a link's address |
| `scan.rs` | A cursor over text and searches for a pattern that starts with a fixed word |
| `files.rs` | Finding files under a folder, reading one with its line ends made `\n`, a path with `/` between its parts |
| `error.rs` | `WrapError`: what was wrong with a page or with the run facts |
| `fixtures/` | Test pages of each kind (`pages/`) and the run facts for them (`results.json`) |

## Decisions

- **Pages are read by their shape, not parsed.** They are generated HTML whose shape is known, so searching for the fixed words around each part is enough, with no HTML parser and no regular expression crate. A page that does not have the shape, or is in a folder the site does not show, fails the build with its name (`XtaskError::Wrap`); the site is never built from part of the pages.
- **The pages plasTeX and Quarto wrote are only read.** Their content goes to `docs/site/generated/`, so running the task twice on the same inputs gives the same site; the old "already wrapped" refusal went with the wrapping in place.
- **No inline script in a page's head.** A script plasTeX writes in the head is saved as a file beside the page and linked, as the website's shell does for its own. Scripts in a blueprint page's body (the graph's drawing code, plasTeX's own) stay where plasTeX put them, since the pages need them to work.
- **Records end their lines with `\n` on every system.** Pages are read with `\r\n` and `\r` made `\n` (Quarto writes `\r\n` on Windows), so the site is the same on Linux and Windows.
- **It is strict where a loose reading would show wrong text**: a character reference in a title outside the common ones (`references.rs` lists them) stops the build, and so does a value in `results.json` that is neither text nor a whole number where a count is shown.
- **`serde_json` reads `reports/results.json` and writes the records.** It is the module's one dependency and was in the workspace already.
- **Lean files are read as text**, tracking `namespace`, `section` and `end` and skipping comments. A name that is not found stays plain code: the blueprint's own name check (`docs/blueprint/CheckDecls.lean`) is what proves the names exist.
