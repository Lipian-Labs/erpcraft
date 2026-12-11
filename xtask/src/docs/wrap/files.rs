// SPDX-License-Identifier: AGPL-3.0-only
//! Finding and reading the text files the wrapper works on.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::XtaskError;

/// The files in `folder` and the folders under it whose names end with `ending`, sorted folder
/// by folder; none if `folder` is not there. A link to a folder is not followed, so a folder is
/// never read twice under two names. A file with such a name that cannot be looked at (a link
/// to nothing) is an error, not a file left out.
pub(super) fn files_under(folder: &Path, ending: &str) -> Result<Vec<PathBuf>, XtaskError> {
    files_under_except(folder, ending, None)
}

/// As [`files_under`], but a folder named `skipped`, at any depth, is not opened at all: what
/// it holds is neither listed nor able to stop the walk.
pub(super) fn files_under_except(
    folder: &Path,
    ending: &str,
    skipped: Option<&str>,
) -> Result<Vec<PathBuf>, XtaskError> {
    let mut files = Vec::new();
    if folder.is_dir() {
        collect(folder, &Wanted { ending, skipped }, &mut files)?;
    }
    files.sort();
    Ok(files)
}

/// What a walk looks for, and the folder name it stays out of.
struct Wanted<'a> {
    ending: &'a str,
    skipped: Option<&'a str>,
}

fn collect(folder: &Path, wanted: &Wanted, files: &mut Vec<PathBuf>) -> Result<(), XtaskError> {
    for entry in fs::read_dir(folder).map_err(XtaskError::file("read", folder))? {
        let entry = entry.map_err(XtaskError::file("read", folder))?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // The entry's own kind: a link to a folder is a link, not a folder.
        let kind = entry.file_type().map_err(XtaskError::file("read", &path))?;
        if kind.is_dir() {
            if wanted.skipped != Some(name.as_ref()) {
                collect(&path, wanted, files)?;
            }
        } else if name.ends_with(wanted.ending) {
            // Through a link, to what it names: a link to a folder is still not walked.
            let named = fs::metadata(&path).map_err(XtaskError::file("read", &path))?;
            if named.is_file() {
                files.push(path);
            }
        }
    }
    Ok(())
}

/// The text of the file at `path`, its line ends (`\r\n` or a lone `\r`) all made `\n`, so the
/// wrapped pages are the same bytes whichever system built them.
pub(super) fn read_text(path: &Path) -> Result<String, XtaskError> {
    let text = fs::read_to_string(path).map_err(XtaskError::file("read", path))?;
    Ok(if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text })
}

/// `path` as seen from `base`, its parts joined by `/` on every system.
pub(super) fn slashed(path: &Path, base: &Path) -> String {
    let parts: Vec<_> = path
        .strip_prefix(base)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    parts.join("/")
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;

    /// A folder of this test's own under the system's temporary folder, empty.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("xtask-wrap-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Writes `text` to `folder/path`, making the folders on the way.
    pub(crate) fn write(folder: &Path, path: &str, text: &str) {
        let file = folder.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{scratch, write};
    use super::*;

    #[test]
    fn files_are_found_at_any_depth_and_sorted_folder_by_folder() {
        let folder = scratch("files");
        for path in ["b.html", "a/z.html", "a.b/c.html", "a/notes.txt", "a/deep/er.html"] {
            write(&folder, path, "");
        }
        let found: Vec<String> = files_under(&folder, ".html")
            .unwrap()
            .iter()
            .map(|path| slashed(path, &folder))
            .collect();
        assert_eq!(found, ["a/deep/er.html", "a/z.html", "a.b/c.html", "b.html"]);
        assert!(files_under(&folder.join("absent"), ".html").unwrap().is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_not_followed_and_a_link_to_a_file_is_taken() {
        let folder = scratch("links");
        write(&folder, "real/k.lean", "");
        std::os::unix::fs::symlink(folder.join("real"), folder.join("alias")).unwrap();
        std::os::unix::fs::symlink(folder.join("real/k.lean"), folder.join("link.lean")).unwrap();
        let found: Vec<String> = files_under(&folder, ".lean")
            .unwrap()
            .iter()
            .map(|path| slashed(path, &folder))
            .collect();
        assert_eq!(found, ["link.lean", "real/k.lean"]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nothing_is_an_error_that_names_it() {
        let folder = scratch("dangling-link");
        write(&folder, "real/k.lean", "");
        std::os::unix::fs::symlink(folder.join("gone.lean"), folder.join("real/x.lean")).unwrap();
        let error = files_under(&folder, ".lean").unwrap_err();
        assert!(matches!(error, XtaskError::File { action: "read", .. }), "{error}");
        assert!(error.to_string().contains("x.lean"), "{error}");
        // A name that is not looked for is not looked at.
        assert_eq!(files_under(&folder, ".html").unwrap(), Vec::<PathBuf>::new());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_skipped_folder_is_not_listed() {
        let folder = scratch("skipped");
        for path in ["K.lean", ".lake/packages/M.lean", "deep/.lake/N.lean", "deep/O.lean"] {
            write(&folder, path, "");
        }
        let found: Vec<String> = files_under_except(&folder, ".lean", Some(".lake"))
            .unwrap()
            .iter()
            .map(|path| slashed(path, &folder))
            .collect();
        assert_eq!(found, ["K.lean", "deep/O.lean"]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nothing_in_a_skipped_folder_does_not_stop_the_walk() {
        let folder = scratch("skipped-dangling");
        write(&folder, "K.lean", "");
        write(&folder, ".lake/build/real.lean", "");
        let stale = folder.join(".lake/build/stale.lean");
        std::os::unix::fs::symlink(folder.join("gone.lean"), stale).unwrap();
        let found = files_under_except(&folder, ".lean", Some(".lake")).unwrap();
        assert_eq!(found, [folder.join("K.lean")]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn every_line_end_is_read_as_a_line_feed() {
        let folder = scratch("line-ends");
        write(&folder, "page.html", "one\r\ntwo\rthree\n\r\n");
        assert_eq!(read_text(&folder.join("page.html")).unwrap(), "one\ntwo\nthree\n\n");
        fs::remove_dir_all(&folder).unwrap();
    }
}
