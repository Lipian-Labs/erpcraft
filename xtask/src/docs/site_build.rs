// SPDX-License-Identifier: AGPL-3.0-only
//! Builds the docs site's Astro project (`docs/site/`) with npm: `npm ci` when its packages are
//! missing or older than its lock file, then `npm run build`, which writes `docs/site/dist/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::tools::{Step, is_installed, version_text};
use crate::error::XtaskError;

const NODE_HINT: &str = "Install Node.js 22.23.4 or later (it comes with npm) from \
                         https://nodejs.org: the docs site is built with Astro.";
/// The oldest Node.js the locked Astro starts on: its `engines` field in the lock file, which
/// `docs/site/package.json` repeats. A test holds the two together.
const NODE_MINIMUM: [u32; 3] = [22, 23, 4];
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

/// The version in what `node --version` prints (`v22.23.4`), if it has that shape.
fn node_version(printed: &str) -> Option<[u32; 3]> {
    let mut parts = printed.trim().strip_prefix('v')?.split('.');
    let mut version = [0; 3];
    for part in &mut version {
        *part = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

/// Fails when Node.js or npm is missing or Node.js is too old for Astro, so the task stops
/// before the long builds. A version printed in a shape this does not know is let through:
/// Astro checks it again when it starts.
pub(crate) fn check_tools() -> Result<(), XtaskError> {
    let missing = || XtaskError::MissingTool { tool: "node", hint: NODE_HINT };
    let printed = version_text("node", "--version").ok_or_else(missing)?;
    if !is_installed(npm(), "--version") {
        return Err(missing());
    }
    match node_version(&printed) {
        Some(found) if found < NODE_MINIMUM => Err(XtaskError::OldTool {
            tool: "node",
            found: printed.trim().to_owned(),
            hint: NODE_HINT,
        }),
        _ => Ok(()),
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
    fn node_versions_are_read_and_compared_with_the_minimum() {
        assert_eq!(node_version("v22.23.4\n"), Some([22, 23, 4]));
        assert_eq!(node_version("v26.11.1\r\n"), Some([26, 11, 1]));
        assert_eq!(node_version("22.23.4"), None);
        assert_eq!(node_version("v22.23"), None);
        assert_eq!(node_version("v22.23.4.1"), None);
        assert_eq!(node_version("v22.x.4"), None);
        assert!([22, 12, 0] < NODE_MINIMUM);
        assert!([22, 23, 3] < NODE_MINIMUM);
        assert!([22, 23, 4] >= NODE_MINIMUM);
        assert!([24, 0, 0] >= NODE_MINIMUM);
    }

    #[test]
    fn the_minimum_is_the_one_astro_and_the_project_declare() {
        let [major, minor, patch] = NODE_MINIMUM;
        let declared = format!("\"node\": \">={major}.{minor}.{patch}\"");
        let site = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("docs").join("site");
        let project = fs::read_to_string(site.join("package.json")).unwrap();
        assert!(project.contains(&declared), "docs/site/package.json");
        let lock = fs::read_to_string(site.join(LOCK_FILE)).unwrap();
        let astro = lock.split_once("\"node_modules/astro\": {").unwrap().1;
        let engines = astro.split_once("\"engines\": {").unwrap().1;
        let node = engines.lines().find(|line| line.contains("\"node\"")).unwrap();
        assert!(node.contains(&declared), "astro in the lock file asks for {node}");
        assert!(NODE_HINT.contains(&format!("{major}.{minor}.{patch}")));
    }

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
