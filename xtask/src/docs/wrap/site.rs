// SPDX-License-Identifier: AGPL-3.0-only
//! Writes the records of every page into the docs site's generated folder
//! (`docs/site/generated/`), which the Astro build reads (`docs/site/src/data/records.ts`):
//!
//! - `pages/<route>.html`: the page's content;
//! - `pages/<route>.json`: its record (`page.rs`);
//! - `public/<route>.head-<n>.js`: a script plasTeX wrote in the page's head, moved to a file;
//! - `site.json`: whether the site has the blueprint, and the last proof run's facts.
//!
//! The pages plasTeX and Quarto wrote are only read, never changed.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::blueprint::{Blueprint, chapters};
use super::error::WrapError;
use super::facts::facts;
use super::files::{files_under, read_text, slashed};
use super::lean_names::lean_sources;
use super::page::{Record, record};
use crate::error::XtaskError;

const OVERVIEW: &str = "index.html";
const RESULTS: &str = "reports/results.json";

/// Where the pages are read from.
pub(crate) struct Sources<'a> {
    /// The HTML blueprint plasTeX wrote (`docs/blueprint/web/`); none with `--reports-only`.
    pub(crate) blueprint: Option<&'a Path>,
    /// The reports Quarto rendered (`reports/_output/`).
    pub(crate) reports: &'a Path,
}

/// Writes into `generated` the record and content of every page in `sources`, with the run
/// facts of `reports/results.json` and links to the Lean sources in `erpcraft-spec`, both
/// under the repository at `root`. Says how many pages it wrote. A page of another shape than
/// expected stops it, named in the error.
pub(crate) fn write_records(
    root: &Path,
    sources: &Sources<'_>,
    generated: &Path,
) -> Result<usize, XtaskError> {
    let results = read_text(&root.join(RESULTS))?;
    let facts = facts(&results).map_err(XtaskError::wrap(RESULTS))?;
    let blueprint = match sources.blueprint {
        Some(web) => Some(blueprint(root, web)?),
        None => None,
    };
    let mut pages = Vec::new();
    if let Some(web) = sources.blueprint {
        pages.extend(files_under(web, ".html")?.into_iter().map(|path| ("blueprint", web, path)));
    }
    let reports = files_under(sources.reports, ".html")?;
    pages.extend(reports.into_iter().map(|path| ("report", sources.reports, path)));
    for (folder, base, path) in &pages {
        let name = format!("{folder}/{}", slashed(path, base));
        let page = record(&read_text(path)?, &name, blueprint.as_ref())
            .map_err(XtaskError::wrap(&name))?;
        save(&page, generated)?;
    }
    let site = json!({ "blueprint": blueprint.is_some(), "facts": facts });
    write_json(&generated.join("site.json"), &site)?;
    Ok(pages.len())
}

/// The blueprint's chapters, read from its overview, and the Lean names' sources.
fn blueprint(root: &Path, web: &Path) -> Result<Blueprint, XtaskError> {
    let overview = read_text(&web.join(OVERVIEW))?;
    let name = format!("blueprint/{OVERVIEW}");
    let chapters = chapters(&overview).map_err(XtaskError::wrap(&name))?;
    Ok(Blueprint { chapters, sources: lean_sources(root)? })
}

/// Saves the content and record of `page`, and the scripts moved out of its head.
fn save(page: &Record, generated: &Path) -> Result<(), XtaskError> {
    let pages = generated.join("pages");
    write(&pages.join(format!("{}.html", page.route)), &page.body)?;
    write_json(&pages.join(format!("{}.json", page.route)), &page.to_json())?;
    for moved in &page.head.moved {
        write(&generated.join("public").join(&moved.name), &moved.text)?;
    }
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<(), XtaskError> {
    let name = path.display().to_string();
    let text = serde_json::to_string_pretty(value)
        .map_err(WrapError::from)
        .map_err(XtaskError::wrap(&name))?;
    write(path, &format!("{text}\n"))
}

/// Writes `text` to `path`, making the folders on the way.
fn write(path: &Path, text: &str) -> Result<(), XtaskError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(XtaskError::file("create", parent))?;
    }
    fs::write(path, text).map_err(XtaskError::file("write", path))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::files::testing::{scratch, write};
    use super::*;

    const HEAD: &str = "<html><head><title>T</title></head>";

    /// A repository with results, one Lean file and one report, and the folder records go to.
    fn repository(name: &str) -> (PathBuf, PathBuf) {
        let root = scratch(name);
        write(&root, RESULTS, r#"{"theorems": [{}], "run": {"date": "2026-12-09T18:09:05Z"}}"#);
        write(&root, "erpcraft-spec/K.lean", "namespace ERPCraft\ndef Posting := Nat\n");
        let report = "<section id=\"a\" class=\"level2\"><h2>A</h2></section><script>q()</script>";
        let page = format!("{HEAD}<body>{report}</body></html>");
        write(&root, "reports/_output/run-report.html", &page);
        let generated = root.join("generated");
        (root, generated)
    }

    fn read(generated: &Path, path: &str) -> String {
        fs::read_to_string(generated.join(path)).unwrap()
    }

    fn json(generated: &Path, path: &str) -> Value {
        serde_json::from_str(&read(generated, path)).unwrap()
    }

    #[test]
    fn a_site_with_the_blueprint_has_a_record_for_every_page() {
        let (root, generated) = repository("records-full");
        let toc = "<nav class=\"toc\"><a href=\"sect0001.html\"><span class=\"toc_ref\">1</span> \
                   <span class=\"toc_entry\">One</span></a></nav>";
        let head = "<html><head><title>One</title><script>MathJax = {};</script></head>";
        let page = |content: &str| format!("{head}<body><header>h</header>{content}</body></html>");
        write(&root, "web/index.html", &page(toc));
        let link = "<a href=\"https://docs/find/#doc/ERPCraft.Posting\" class=\"lean_decl\">P</a>";
        write(&root, "web/sect0001.html", &page(link));
        let web = root.join("web");
        let sources = Sources { blueprint: Some(&web), reports: &root.join("reports/_output") };

        assert_eq!(write_records(&root, &sources, &generated).unwrap(), 3);
        let chapter = read(&generated, "pages/blueprint/sect0001.html");
        assert!(chapter.contains(
            "<a href=\"https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/K.lean#L2\" \
             class=\"lean_decl\"><code>P</code></a>"
        ));
        let record = json(&generated, "pages/blueprint/sect0001.json");
        assert_eq!(record["head"], json!([{"script": "sect0001.head-1.js"}]));
        assert_eq!(read(&generated, "public/blueprint/sect0001.head-1.js"), "MathJax = {};");
        let site = json(&generated, "site.json");
        assert_eq!(site, json!({"blueprint": true, "facts": ["1 theorems", "run 2026-12-09"]}));
        assert!(!read(&generated, "pages/report/run-report.html").contains("<script"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_site_without_the_blueprint_says_so() {
        let (root, generated) = repository("records-reports-only");
        let sources = Sources { blueprint: None, reports: &root.join("reports/_output") };
        assert_eq!(write_records(&root, &sources, &generated).unwrap(), 1);
        assert_eq!(json(&generated, "site.json")["blueprint"], json!(false));
        let record = json(&generated, "pages/report/run-report.json");
        assert_eq!(record["route"], "report/run-report");
        assert_eq!(record["facts"], true);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_page_of_another_shape_stops_the_build_and_is_named() {
        let (root, generated) = repository("records-bad-page");
        let broken = format!("{HEAD}<body><p>none</p></body></html>");
        write(&root, "reports/_output/broken.html", &broken);
        let sources = Sources { blueprint: None, reports: &root.join("reports/_output") };
        let error = write_records(&root, &sources, &generated).unwrap_err().to_string();
        assert!(error.contains("report/broken.html") && error.contains("no sections"), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn results_and_a_blueprint_of_another_shape_are_named() {
        let (root, generated) = repository("records-bad-inputs");
        write(&root, "web/index.html", &format!("{HEAD}<body></body></html>"));
        let web = root.join("web");
        let sources = Sources { blueprint: Some(&web), reports: &root.join("reports/_output") };
        let error = write_records(&root, &sources, &generated).unwrap_err().to_string();
        assert!(error.contains("blueprint/index.html"), "{error}");
        assert!(error.contains("no chapter list"), "{error}");
        write(&root, RESULTS, "[]");
        let error = write_records(&root, &sources, &generated).unwrap_err().to_string();
        assert!(error.contains(RESULTS), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }
}
