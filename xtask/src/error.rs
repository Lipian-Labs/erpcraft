// SPDX-License-Identifier: AGPL-3.0-only
//! Why a task stopped, in words the person running it can act on.

use std::path::PathBuf;
use std::process::ExitStatus;

use crate::docs::WrapError;

/// Why a task stopped.
#[derive(Debug, thiserror::Error)]
pub(crate) enum XtaskError {
    /// The command line was not understood; the message says how to call it.
    #[error("{0}")]
    Usage(String),
    /// A program a step needs is not installed, or not on `PATH`.
    #[error("{tool} was not found. {hint}")]
    MissingTool {
        /// The program looked for.
        tool: &'static str,
        /// How to get it, or what to run instead.
        hint: &'static str,
    },
    /// A program a step needs is installed, but in a version too old for it.
    #[error("{tool} {found} is too old. {hint}")]
    OldTool {
        /// The program.
        tool: &'static str,
        /// The version it printed.
        found: String,
        /// The version needed, and how to get it.
        hint: &'static str,
    },
    /// A step's program could not be started.
    #[error("could not start {step}: {source}")]
    Start {
        /// The step, as shown to the user.
        step: String,
        /// The operating system's reason.
        source: std::io::Error,
    },
    /// A step's program ran and failed; its own output says why.
    #[error("{step} failed ({status}). {hint}")]
    Failed {
        /// The step, as shown to the user.
        step: String,
        /// How it ended.
        status: ExitStatus,
        /// What usually causes it.
        hint: &'static str,
    },
    /// Something the site is made from is missing.
    #[error("{} is missing. {hint}", path.display())]
    Missing {
        /// The file or folder looked for.
        path: PathBuf,
        /// Which step makes it.
        hint: &'static str,
    },
    /// A file or folder could not be read, written or removed.
    #[error("could not {action} {}: {source}", path.display())]
    File {
        /// What was being done.
        action: &'static str,
        /// The file or folder.
        path: PathBuf,
        /// The operating system's reason.
        source: std::io::Error,
    },
    /// A page of the site, or a file the pages are made from, has another shape than the
    /// record writer expects.
    #[error("could not read the docs site's pages: {name}: {problem}")]
    Wrap {
        /// The page, as its path in the site, or the file, as its path in the repository.
        name: String,
        /// What is wrong with it.
        #[source]
        problem: WrapError,
    },
    /// A line owed to the person running the task could not be written.
    #[error("could not write to standard output: {0}")]
    Output(std::io::Error),
    /// A folder the site is built in is a link to somewhere else.
    #[error(
        "{} is a link. The folder is emptied before the site is built, so it must be a folder \
         of its own: remove the link and run this again.",
        path.display()
    )]
    LinkedSite {
        /// The folder (`site/` or `docs/site/generated/`).
        path: PathBuf,
    },
    /// The server could not listen on its port.
    #[error("could not serve on {address}: {source}. Try another port with --port.")]
    Listen {
        /// The address asked for.
        address: String,
        /// The operating system's reason.
        source: std::io::Error,
    },
}

impl XtaskError {
    /// A [`XtaskError::File`] for `action` on `path`.
    pub(crate) fn file(
        action: &'static str,
        path: impl Into<PathBuf>,
    ) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::File { action, path, source }
    }

    /// A [`XtaskError::Wrap`] for the page or file called `name`.
    pub(crate) fn wrap(name: &str) -> impl FnOnce(WrapError) -> Self {
        let name = name.to_owned();
        move |problem| Self::Wrap { name, problem }
    }
}
