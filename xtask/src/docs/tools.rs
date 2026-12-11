// SPDX-License-Identifier: AGPL-3.0-only
//! Finding and running the programs the docs site is built with.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::error::XtaskError;
use crate::output::say;

/// The bash that runs the repository's scripts. On Windows a program started by name is looked
/// for in the system folder before `PATH`, and the `bash.exe` there starts WSL's default
/// distribution, which has none of this machine's tools: so the first `bash.exe` on `PATH`
/// outside the system folder (Git Bash) is named by its full path.
pub(crate) fn bash() -> String {
    if !cfg!(windows) {
        return "bash".to_owned();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .filter(|folder| !is_system_folder(folder))
        .map(|folder| folder.join("bash.exe"))
        .find(|bash| bash.is_file())
        .map_or_else(|| "bash".to_owned(), |bash| bash.to_string_lossy().into_owned())
}

/// Whether `folder` is Windows' own program folder (`System32`, or `Sysnative` seen from a
/// 32-bit program).
fn is_system_folder(folder: &Path) -> bool {
    folder.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        name.eq_ignore_ascii_case("System32") || name.eq_ignore_ascii_case("Sysnative")
    })
}

/// Whether `program` can be started: it is installed, on `PATH` and runs here. A program that
/// starts and then fails still counts; one that cannot be started for any reason does not.
pub(crate) fn is_installed(program: &str, version_flag: &str) -> bool {
    let started = Command::new(program)
        .arg(version_flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    started.is_ok()
}

/// What `program` prints when asked for its version, or nothing when it cannot be started or
/// prints something that is not text.
pub(crate) fn version_text(program: &str, version_flag: &str) -> Option<String> {
    let output = Command::new(program)
        .arg(version_flag)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(output.stdout).ok()
}

/// A step: what to call it, the command, and what usually makes it fail.
pub(crate) struct Step<'a> {
    pub(crate) name: &'a str,
    pub(crate) words: &'a [&'a str],
    pub(crate) hint: &'static str,
}

impl Step<'_> {
    /// Runs the step in `folder`, its output going straight to the terminal.
    pub(crate) fn run_in(&self, folder: &Path) -> Result<(), XtaskError> {
        let Some((program, arguments)) = self.words.split_first() else {
            return Ok(());
        };
        say(&format!("==> {}: {}", self.name, self.words.join(" ")))?;
        let status = Command::new(program)
            .args(arguments)
            .current_dir(folder)
            .stdin(Stdio::null())
            .status()
            .map_err(|source| XtaskError::Start { step: self.name.to_owned(), source })?;
        if status.success() {
            Ok(())
        } else {
            Err(XtaskError::Failed { step: self.name.to_owned(), status, hint: self.hint })
        }
    }
}
