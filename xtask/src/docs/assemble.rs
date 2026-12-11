// SPDX-License-Identifier: AGPL-3.0-only
//! Puts the docs site together in `site/` (never committed) from what the builds left:
//!
//! - `site/index.html`, `site/settings.html`: the landing page and settings (`docs/site/`);
//! - `site/blueprint/`: the HTML blueprint and `print.pdf` (left out with `--reports-only`);
//! - `site/report/`: every report Quarto rendered (`reports/_output/*.html`);
//! - `site/style/`: ERPCraft's stylesheets, scripts, fonts and vendored libraries (`docs/style/`);
//!
//! then the `wrap` module gives every page the same header and contents menu. Every link is
//! relative, so the folder works from any web server.

use std::fs;
use std::path::{Path, PathBuf};

use super::wrap::wrap_site;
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
    refuse_link(&site)?;
    empty(&site)?;
    if blueprint {
        copy_blueprint(root, &site)?;
    }
    copy_reports(root, &site)?;
    let style = root.join("docs").join("style");
    copy_files(&style, &site.join("style"), &["css", "js"])?;
    for folder in ["fonts", "vendor"] {
        copy_tree(&style.join(folder), &site.join("style").join(folder))?;
    }
    for page in ["index.html", "settings.html"] {
        copy(&root.join("docs").join("site").join(page), &site.join(page))?;
    }
    let pages = wrap_site(root)?;
    say(&format!("==> wrap pages: {pages} pages wrapped"))?;
    Ok(site)
}

/// Refuses a site folder that is a link: emptying it would remove files somewhere else.
fn refuse_link(site: &Path) -> Result<(), XtaskError> {
    match fs::symlink_metadata(site) {
        Ok(found) if found.file_type().is_symlink() => {
            Err(XtaskError::LinkedSite { path: site.to_path_buf() })
        }
        // Not there yet (it is made next), or a folder of its own.
        _ => Ok(()),
    }
}

/// Copies every report Quarto rendered. The run report must be among them: the landing page
/// and every page's header link to it.
fn copy_reports(root: &Path, site: &Path) -> Result<(), XtaskError> {
    let reports = root.join("reports").join("_output");
    let run_report = reports.join(RUN_REPORT);
    if !run_report.is_file() {
        return Err(XtaskError::Missing { path: run_report, hint: REPORTS_HINT });
    }
    copy_files(&reports, &site.join("report"), &["html"]).map(|_| ())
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
    if !from.is_file() {
        return Err(XtaskError::Missing {
            path: from.to_path_buf(),
            hint: "It is part of the repository.",
        });
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(XtaskError::file("create", parent))?;
    }
    fs::copy(from, to).map(|_| ()).map_err(XtaskError::file("copy", from))
}

/// Copies the files of `from` with one of `extensions` into `to`, and says how many.
fn copy_files(from: &Path, to: &Path, extensions: &[&str]) -> Result<usize, XtaskError> {
    if !from.is_dir() {
        return Ok(0);
    }
    let wanted = |path: &PathBuf| {
        let extension = path.extension().and_then(|extension| extension.to_str());
        path.is_file() && extension.is_some_and(|extension| extensions.contains(&extension))
    };
    let files: Vec<PathBuf> = entries(from)?.into_iter().filter(wanted).collect();
    for file in &files {
        if let Some(name) = file.file_name() {
            copy(file, &to.join(name))?;
        }
    }
    Ok(files.len())
}

/// Copies the folder `from`, and everything in it, to `to`.
fn copy_tree(from: &Path, to: &Path) -> Result<(), XtaskError> {
    fs::create_dir_all(to).map_err(XtaskError::file("create", to))?;
    for entry in entries(from)? {
        let Some(name) = entry.file_name() else { continue };
        if entry.is_dir() {
            copy_tree(&entry, &to.join(name))?;
        } else {
            copy(&entry, &to.join(name))?;
        }
    }
    Ok(())
}

/// Copies the HTML blueprint and its PDF, which `docs/blueprint/build.sh` builds.
fn copy_blueprint(root: &Path, site: &Path) -> Result<(), XtaskError> {
    let blueprint = root.join("docs").join("blueprint");
    let (web, pdf) = (blueprint.join("web"), blueprint.join("print").join("print.pdf"));
    for built in [web.join("index.html"), pdf.clone()] {
        if !built.is_file() {
            return Err(XtaskError::Missing { path: built, hint: BLUEPRINT_HINT });
        }
    }
    copy_tree(&web, &site.join("blueprint"))?;
    copy(&pdf, &site.join("blueprint").join("print.pdf"))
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
    fn copy_files_takes_only_the_extensions_asked_for() {
        let folder = scratch("copy-files");
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir_all(from.join("nested.html")).unwrap();
        for name in ["a.html", "b.html", "notes.txt"] {
            fs::write(from.join(name), name).unwrap();
        }
        assert_eq!(copy_files(&from, &to, &["html"]).unwrap(), 2);
        assert_eq!(entries(&to).unwrap(), [to.join("a.html"), to.join("b.html")]);
        assert_eq!(copy_files(&folder.join("absent"), &to, &["html"]).unwrap(), 0);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn copy_tree_keeps_the_folders() {
        let folder = scratch("copy-tree");
        let (from, to) = (folder.join("from"), folder.join("to"));
        fs::create_dir_all(from.join("fonts").join("plex")).unwrap();
        fs::write(from.join("fonts").join("plex").join("sans.woff2"), "font").unwrap();
        copy_tree(&from, &to).unwrap();
        let copied = to.join("fonts").join("plex").join("sans.woff2");
        assert_eq!(fs::read_to_string(copied).unwrap(), "font");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reports_without_the_run_report_are_refused() {
        let folder = scratch("no-run-report");
        let output = folder.join("reports").join("_output");
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("other.html"), "other").unwrap();
        let error = copy_reports(&folder, &folder.join("site")).unwrap_err();
        assert!(matches!(error, XtaskError::Missing { .. }), "{error}");
        fs::write(output.join(RUN_REPORT), "run").unwrap();
        copy_reports(&folder, &folder.join("site")).unwrap();
        let copied = folder.join("site").join("report");
        assert_eq!(entries(&copied).unwrap(), [copied.join("other.html"), copied.join(RUN_REPORT)]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_site_folder_that_is_a_link_is_refused_and_its_target_left_alone() {
        let folder = scratch("linked-site");
        let elsewhere = folder.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(elsewhere.join("keep.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder.join("site")).unwrap();
        let error = assemble(&folder, false).unwrap_err();
        assert!(matches!(error, XtaskError::LinkedSite { .. }), "{error}");
        assert!(elsewhere.join("keep.txt").is_file());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_site_folder_of_its_own_or_not_there_yet_is_accepted() {
        let folder = scratch("own-site");
        refuse_link(&folder.join("site")).unwrap();
        fs::create_dir_all(folder.join("site")).unwrap();
        refuse_link(&folder.join("site")).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_blueprint_that_was_not_built_is_named() {
        let folder = scratch("no-blueprint");
        let error = copy_blueprint(&folder, &folder.join("site")).unwrap_err();
        assert!(matches!(error, XtaskError::Missing { .. }), "{error}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
