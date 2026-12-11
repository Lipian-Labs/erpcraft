// SPDX-License-Identifier: AGPL-3.0-only
//! Builds the docs site's Astro project (`docs/site/`) with npm: `npm ci` when its packages are
//! missing or older than its lock file, then `npm run build`, which writes `docs/site/dist/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::tools::{Step, is_installed};
use crate::error::XtaskError;

const NODE_HINT: &str = "Install Node.js 22.12 or later (it comes with npm) from \
                         https://nodejs.org: the docs site is built with Astro.";
const LOCK_HINT: &str = "Make it with npm install in docs/site, and commit it.";
const INSTALL_HINT: &str = "npm's output above says why; deleting docs/site/node_modules and \
                            running this again starts from a clean copy.";
const BUILD_HINT: &str = "Astro's output above names the page or file. A missing record means \
                          docs/site/generated is stale: run this without --serve first.";
const LOCK_FILE: &str = "package-lock.json";
/// npm's own record of what it installed, written last by `npm ci`.
const INSTALLED: [&str; 2] = ["node_modules", ".package-lock.json"];

/// npm's program name: on Windows it is a batch file, which is started only by its full name.
fn npm() -> &'static str {
    if cfg!(windows) { "npm.cmd" } else { "npm" }
}

/// When the file at `path` was last changed, if it is there.
fn changed(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).and_then(|found| found.modified()).ok()
}

/// Whether the packages of the project in `project` must be installed: they are not there, or
/// the lock file changed after they were.
fn needs_install(project: &Path) -> bool {
    let [folder, file] = INSTALLED;
    match (changed(&project.join(folder).join(file)), changed(&project.join(LOCK_FILE))) {
        (Some(installed), Some(locked)) => installed < locked,
        _ => true,
    }
}

/// Fails when Node.js or npm is missing, so the task stops before the long builds.
pub(crate) fn check_tools() -> Result<(), XtaskError> {
    if is_installed("node", "--version") && is_installed(npm(), "--version") {
        Ok(())
    } else {
        Err(XtaskError::MissingTool { tool: "node", hint: NODE_HINT })
    }
}

/// Builds the project in `project` and returns the folder it built.
pub(crate) fn build(project: &Path) -> Result<PathBuf, XtaskError> {
    check_tools()?;
    let lock = project.join(LOCK_FILE);
    if !lock.is_file() {
        return Err(XtaskError::Missing { path: lock, hint: LOCK_HINT });
    }
    if needs_install(project) {
        Step { name: "site packages", words: &[npm(), "ci"], hint: INSTALL_HINT }
            .run_in(project)?;
    }
    Step { name: "site", words: &[npm(), "run", "build"], hint: BUILD_HINT }.run_in(project)?;
    let built = project.join("dist");
    let landing = built.join("index.html");
    if !landing.is_file() {
        return Err(XtaskError::Missing { path: landing, hint: BUILD_HINT });
    }
    Ok(built)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_installed_when_missing_or_older_than_the_lock_file() {
        let project = std::env::temp_dir().join(format!("xtask-{}-npm", std::process::id()));
        let _ = fs::remove_dir_all(&project);
        fs::create_dir_all(project.join("node_modules")).unwrap();
        assert!(needs_install(&project));
        fs::write(project.join("node_modules").join(".package-lock.json"), "{}").unwrap();
        assert!(needs_install(&project), "no lock file");
        fs::write(project.join(LOCK_FILE), "{}").unwrap();
        let installed = project.join("node_modules").join(".package-lock.json");
        let lock_time = changed(&project.join(LOCK_FILE)).unwrap();
        let minute = std::time::Duration::from_secs(60);
        let later = lock_time.checked_add(minute).unwrap();
        fs::File::options().write(true).open(&installed).unwrap().set_modified(later).unwrap();
        assert!(!needs_install(&project));
        let earlier = lock_time.checked_sub(minute).unwrap();
        fs::File::options().write(true).open(&installed).unwrap().set_modified(earlier).unwrap();
        assert!(needs_install(&project));
        fs::remove_dir_all(&project).unwrap();
    }
}
