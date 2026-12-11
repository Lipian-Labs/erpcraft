// SPDX-License-Identifier: AGPL-3.0-only
//! Puts the docs site together in `site/` (never committed) from what the builds left:
//!
//! 1. `docs/site/generated/` (never committed) is filled: the `wrap` module writes there a
//!    record and the content of every blueprint page (`docs/blueprint/web/`, left out with
//!    `--reports-only`) and report (`reports/_output/*.html`), and the blueprint's other files
//!    and `print.pdf` go to `generated/public/blueprint/`;
//! 2. the Astro project in `docs/site/` builds the pages in the Lipian Labs website's shell
//!    (`npm ci` when its packages are missing or out of date, then `npm run build`);
//! 3. what it built (`docs/site/dist/`) is copied to `site/`.
//!
//! The site is built for `https://lipian-labs.github.io/erpcraft/`: its addresses start with
//! `/erpcraft/`, so it is served from a folder of that name (`--serve` does so).

use std::fs;
use std::path::{Path, PathBuf};

use super::site_build;
use super::wrap::{Sources, write_records};
use crate::error::XtaskError;
use crate::output::say;

const BLUEPRINT_HINT: &str = "Build the blueprint (cargo xtask docs without --assemble-only), \
                              or leave it out with --reports-only.";
const REPORTS_HINT: &str =
    "Render the reports (cargo xtask docs without --assemble-only, or quarto render reports).";
const RUN_REPORT: &str = "run-report.html";

/// Builds `site/` under `root` and returns its path.
pub(crate) fn assemble(root: &Path, blueprint: bool) -> Result<PathBuf, XtaskError> {
    let site = root.join("site");
    let project = root.join("docs").join("site");
    let generated = project.join("generated");
    refuse_link(&site)?;
    refuse_link(&generated)?;
    empty(&generated)?;
    let web = root.join("docs").join("blueprint").join("web");
    if blueprint {
        copy_blueprint(root, &generated.join("public").join("blueprint"))?;
    }
    let reports = reports(root)?;
    let sources = Sources { blueprint: blueprint.then_some(web.as_path()), reports: &reports };
    let pages = write_records(root, &sources, &generated)?;
    say(&format!("==> records: {pages} pages written to docs/site/generated"))?;
    let built = site_build::build(&project)?;
    empty(&site)?;
    copy_tree(&built, &site)?;
    Ok(site)
}

/// Refuses a folder that is a link: emptying it would remove files somewhere else.
fn refuse_link(folder: &Path) -> Result<(), XtaskError> {
    match fs::symlink_metadata(folder) {
        Ok(found) if found.file_type().is_symlink() => {
            Err(XtaskError::LinkedSite { path: folder.to_path_buf() })
        }
        // Not there yet (it is made next), or a folder of its own.
        _ => Ok(()),
    }
}

/// The folder of the rendered reports. The run report must be among them: the landing page and
/// every page's header link to it.
fn reports(root: &Path) -> Result<PathBuf, XtaskError> {
    let reports = root.join("reports").join("_output");
    let run_report = reports.join(RUN_REPORT);
    if !run_report.is_file() {
        return Err(XtaskError::Missing { path: run_report, hint: REPORTS_HINT });
    }
    Ok(reports)
}

/// Empties `folder`, making it first if need be. The folder itself stays, so a web server
/// serving it can keep running.
fn empty(folder: &Path) -> Result<(), XtaskError> {
    fs::create_dir_all(folder).map_err(XtaskError::file("create", folder))?;
    for entry in entries(folder)? {
        let removed =
            if entry.is_dir() { fs::remove_dir_all(&entry) } else { fs::remove_file(&entry) };
        removed.map_err(XtaskError::file("remove", &entry))?;
    }
    Ok(())
}

/// The paths in `folder`, sorted.
fn entries(folder: &Path) -> Result<Vec<PathBuf>, XtaskError> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(folder).map_err(XtaskError::file("read", folder))? {
        paths.push(entry.map_err(XtaskError::file("read", folder))?.path());
    }
    paths.sort();
    Ok(paths)
}

fn copy(from: &Path, to: &Path) -> Result<(), XtaskError> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(XtaskError::file("create", parent))?;
    }
    fs::copy(from, to).map(|_| ()).map_err(XtaskError::file("copy", from))
}

/// Whether `path` is a page, which the site builds from its record rather than copying.
fn is_page(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("html"))
}

/// Copies the folder `from`, and everything in it but the files `left_out` names, to `to`.
fn copy_tree_except(
    from: &Path,
    to: &Path,
    left_out: &dyn Fn(&Path) -> bool,
) -> Result<(), XtaskError> {
    fs::create_dir_all(to).map_err(XtaskError::file("create", to))?;
    for entry in entries(from)? {
        let Some(name) = entry.file_name() else { continue };
        if entry.is_dir() {
            copy_tree_except(&entry, &to.join(name), left_out)?;
        } else if !left_out(&entry) {
            copy(&entry, &to.join(name))?;
        }
    }
    Ok(())
}

/// Copies the folder `from`, and everything in it, to `to`.
fn copy_tree(from: &Path, to: &Path) -> Result<(), XtaskError> {
    copy_tree_except(from, to, &|_| false)
}

/// Copies the HTML blueprint's files other than its pages (its scripts, styles, images and the
/// graph's WebAssembly), and its PDF, which `docs/blueprint/build.sh` builds, to `to`.
fn copy_blueprint(root: &Path, to: &Path) -> Result<(), XtaskError> {
    let blueprint = root.join("docs").join("blueprint");
    let (web, pdf) = (blueprint.join("web"), blueprint.join("print").join("print.pdf"));
    for built in [web.join("index.html"), pdf.clone()] {
        if !built.is_file() {
            return Err(XtaskError::Missing { path: built, hint: BLUEPRINT_HINT });
        }
    }
    copy_tree_except(&web, to, &is_page)?;
    copy(&pdf, &to.join("print.pdf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of this test's own under the system's temporary folder, empty.
    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("xtask-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn empty_removes_what_is_in_the_folder_and_keeps_the_folder() {
        let folder = scratch("empty");
        fs::create_dir_all(folder.join("old").join("deeper")).unwrap();
        fs::write(folder.join("old").join("page.html"), "old").unwrap();
        fs::write(folder.join("stale.html"), "stale").unwrap();
        empty(&folder).unwrap();
        assert!(folder.is_dir());
        assert!(entries(&folder).unwrap().is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn copy_tree_keeps_the_folders() {
        let folder = scratch("copy-tree");
        let (from, to) = (folder.join("from"), folder.join("to"));
        write(&from.join("_astro").join("deep").join("page.css"), "css");
        copy_tree(&from, &to).unwrap();
        let copied = to.join("_astro").join("deep").join("page.css");
        assert_eq!(fs::read_to_string(copied).unwrap(), "css");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_blueprint_is_copied_without_its_pages_and_with_its_pdf() {
        let folder = scratch("copy-blueprint");
        let blueprint = folder.join("docs").join("blueprint");
        for page in ["index.html", "sect0001.HTML"] {
            write(&blueprint.join("web").join(page), "page");
        }
        write(&blueprint.join("web").join("js").join("plastex.js"), "js");
        write(&blueprint.join("print").join("print.pdf"), "pdf");
        let to = folder.join("public").join("blueprint");
        copy_blueprint(&folder, &to).unwrap();
        assert_eq!(entries(&to).unwrap(), [to.join("js"), to.join("print.pdf")]);
        assert!(to.join("js").join("plastex.js").is_file());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reports_without_the_run_report_are_refused() {
        let folder = scratch("no-run-report");
        let output = folder.join("reports").join("_output");
        write(&output.join("other.html"), "other");
        let error = reports(&folder).unwrap_err();
        assert!(matches!(error, XtaskError::Missing { .. }), "{error}");
        write(&output.join(RUN_REPORT), "run");
        assert_eq!(reports(&folder).unwrap(), output);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// `assemble` refuses `link`, a link to a folder, and leaves what the link names alone.
    #[cfg(unix)]
    fn assert_link_refused(folder: &Path, link: &Path) {
        let elsewhere = folder.join("elsewhere");
        write(&elsewhere.join("keep.txt"), "keep");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, link).unwrap();
        let error = assemble(folder, false).unwrap_err();
        assert!(matches!(error, XtaskError::LinkedSite { .. }), "{error}");
        assert!(elsewhere.join("keep.txt").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_site_folder_that_is_a_link_is_refused_and_its_target_left_alone() {
        let folder = scratch("linked-site");
        assert_link_refused(&folder, &folder.join("site"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_generated_folder_that_is_a_link_is_refused_and_its_target_left_alone() {
        let folder = scratch("linked-generated");
        assert_link_refused(&folder, &folder.join("docs").join("site").join("generated"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_of_its_own_or_not_there_yet_is_accepted() {
        let folder = scratch("own-site");
        refuse_link(&folder.join("site")).unwrap();
        fs::create_dir_all(folder.join("site")).unwrap();
        refuse_link(&folder.join("site")).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_blueprint_that_was_not_built_is_named() {
        let folder = scratch("no-blueprint");
        let error = copy_blueprint(&folder, &folder.join("public")).unwrap_err();
        assert!(matches!(error, XtaskError::Missing { .. }), "{error}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
