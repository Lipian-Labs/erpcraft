// SPDX-License-Identifier: AGPL-3.0-only
//! Wraps every page of an assembled site, in place.

use std::fs;
use std::path::Path;

use super::blueprint::{Blueprint, chapters};
use super::facts::chips;
use super::files::{files_under, read_text, slashed};
use super::lean_names::lean_sources;
use super::page::{Site, wrap_page};
use crate::error::XtaskError;

const OVERVIEW: &str = "blueprint/index.html";
const RESULTS: &str = "reports/results.json";

/// Gives every page of `site/`, under the repository at `root`, the shared header, contents
/// menu, styles and scripts, with the run facts of `reports/results.json` and links to the Lean
/// sources in `erpcraft-spec`. Says how many pages it wrapped. A page of another shape than
/// expected stops it, named in the error; the pages before it stay wrapped.
pub(crate) fn wrap_site(root: &Path) -> Result<usize, XtaskError> {
    let folder = root.join("site");
    let results = read_text(&root.join(RESULTS))?;
    let chips = chips(&results).map_err(XtaskError::wrap(RESULTS))?;
    let site = Site { blueprint: blueprint(root, &folder)?, chips };
    let pages = files_under(&folder, ".html")?;
    for path in &pages {
        let name = slashed(path, &folder);
        let wrapped =
            wrap_page(&read_text(path)?, &name, &site).map_err(XtaskError::wrap(&name))?;
        fs::write(path, wrapped).map_err(XtaskError::file("write", path))?;
    }
    Ok(pages.len())
}

/// The blueprint's chapters and Lean names, if the site in `folder` has a blueprint. No
/// blueprint is not an error; a blueprint without chapters is.
fn blueprint(root: &Path, folder: &Path) -> Result<Option<Blueprint>, XtaskError> {
    if !folder.join("blueprint").is_dir() {
        return Ok(None);
    }
    let overview = read_text(&folder.join(OVERVIEW))?;
    let chapters = chapters(&overview).map_err(XtaskError::wrap(OVERVIEW))?;
    Ok(Some(Blueprint { chapters, sources: lean_sources(root)? }))
}

#[cfg(test)]
mod tests {
    use super::super::files::testing::{scratch, write};
    use super::*;

    const HEAD: &str = "<html><head><title>T</title></head>";
    const SECTIONS: &str = "<nav class=\"k-page-sections\"><ul><li>s</li></ul></nav>";

    /// A repository with results, one Lean file, and a site of the two pages every site has
    /// and one report.
    fn repository(name: &str) -> std::path::PathBuf {
        let root = scratch(name);
        write(&root, RESULTS, r#"{"theorems": [{}], "run": {"date": "2026-12-09T18:09:05Z"}}"#);
        write(&root, "erpcraft-spec/K.lean", "namespace ERPCraft\ndef Posting := Nat\n");
        let landing = format!(
            "{HEAD}<body>\r\n<nav class=\"k-page-sections\"><ul><li><a href=\"#blueprint\">B</a></li>\r\n\
             <li>s</li></ul></nav><h2 id=\"blueprint\">B</h2><ul><li>pages</li></ul>\r\n</body></html>"
        );
        write(&root, "site/index.html", &landing);
        write(&root, "site/settings.html", &format!("{HEAD}<body>{SECTIONS}</body></html>"));
        let report = "<section id=\"a\" class=\"level2\"><h2>A</h2></section>";
        write(&root, "site/report/run-report.html", &format!("{HEAD}<body>{report}</body></html>"));
        write(&root, "site/style/erpcraft.css", "html {}");
        root
    }

    fn page(root: &Path, path: &str) -> String {
        fs::read_to_string(root.join("site").join(path)).unwrap()
    }

    #[test]
    fn a_site_with_the_blueprint_is_wrapped_page_by_page() {
        let root = repository("site-full");
        let toc = "<nav class=\"toc\"><a href=\"sect0001.html\"><span class=\"toc_ref\">1</span> \
                   <span class=\"toc_entry\">One</span></a></nav>";
        let overview = format!("{HEAD}<body><header>h</header>{toc}</body></html>");
        write(&root, "site/blueprint/index.html", &overview);
        let link = "<a href=\"https://docs/find/#doc/ERPCraft.Posting\" class=\"lean_decl\">P</a>";
        let chapter = format!("{HEAD}<body><header>h</header>{link}</body></html>");
        write(&root, "site/blueprint/sect0001.html", &chapter);

        assert_eq!(wrap_site(&root).unwrap(), 5);
        let chapter = page(&root, "blueprint/sect0001.html");
        assert!(
            chapter.contains("<link rel=\"stylesheet\" href=\"../style/erpcraft-blueprint.css\">")
        );
        assert!(chapter.contains(
            "<a href=\"https://github.com/lipian-labs/erpcraft/blob/develop/erpcraft-spec/K.lean#L2\" \
             class=\"lean_decl\"><code>P</code></a>"
        ));
        let landing = page(&root, "index.html");
        assert!(landing.contains("<li><a href=\"blueprint/index.html\">Blueprint</a></li>"));
        assert!(landing.contains("<li class=\"k-chip\">run 2026-12-09</li>"));
        assert!(landing.contains("<ul><li>pages</li></ul>") && !landing.contains('\r'));
        assert!(!page(&root, "settings.html").contains("k-ticker"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_site_without_the_blueprint_says_so_on_its_landing_page() {
        let root = repository("site-reports-only");
        assert_eq!(wrap_site(&root).unwrap(), 3);
        let landing = page(&root, "index.html");
        assert!(landing.contains("The blueprint is not in this copy of the site"));
        assert!(!landing.contains("blueprint/") && !landing.contains("<li>pages</li>"));
        let report = page(&root, "report/run-report.html");
        assert!(!report.contains("Dependency graph") && report.contains("k-ticker"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_page_of_another_shape_stops_the_build_and_is_named() {
        let root = repository("site-bad-page");
        write(&root, "site/report/broken.html", &format!("{HEAD}<body><p>none</p></body></html>"));
        let error = wrap_site(&root).unwrap_err().to_string();
        assert!(error.contains("report/broken.html") && error.contains("no sections"), "{error}");
        // Wrapping again stops at the first page, which is wrapped already.
        let error = wrap_site(&root).unwrap_err().to_string();
        assert!(error.contains("index.html") && error.contains("already wrapped"), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn results_and_a_blueprint_of_another_shape_are_named() {
        let root = repository("site-bad-inputs");
        write(&root, "site/blueprint/index.html", &format!("{HEAD}<body></body></html>"));
        let error = wrap_site(&root).unwrap_err().to_string();
        assert!(error.contains(OVERVIEW) && error.contains("no chapter list"), "{error}");
        write(&root, RESULTS, "[]");
        let error = wrap_site(&root).unwrap_err().to_string();
        assert!(error.contains(RESULTS), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }
}
