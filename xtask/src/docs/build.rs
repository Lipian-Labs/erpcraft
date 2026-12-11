// SPDX-License-Identifier: AGPL-3.0-only
//! The two builds the site is made from: the blueprint and the Quarto reports.

use std::path::Path;

use super::tools::{Step, bash, is_installed};
use super::wsl;
use crate::error::XtaskError;

const REPORTS_ONLY: &str = "Install it, or leave the blueprint out with --reports-only.";
const TEX_HINT: &str = "Install TeX and leanblueprint (on Windows: in a WSL distribution, see \
                        docs/site/README.md), or leave the blueprint out with --reports-only.";
const QUARTO_HINT: &str = "Install Quarto from https://quarto.org, or build the reports where \
                           it is and use --assemble-only here.";
const JUPYTER_HINT: &str = "If Quarto could not run Python: it needs nbclient, nbformat and \
                            ipykernel (pip install them, or set QUARTO_PYTHON to a Python that \
                            has them).";
const BLUEPRINT_HINT: &str =
    "Its output above says which part: the PDF, the web pages or the name checks.";

/// The TeX half's programs, each with the flag that makes it print something and exit.
const TEX_TOOLS: [(&str, &str); 2] = [("latexmk", "-v"), ("plastex", "--help")];
/// What the name checks need on this machine.
const LAKE: (&str, &str) = ("lake", "--version");

/// Where the blueprint's TeX half (`docs/blueprint/build.sh tex`) runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TexHost {
    /// On this machine, with the rest of the build.
    Here,
    /// In this WSL distribution, because TeX is not installed on Windows itself.
    Wsl(String),
}

/// Fails with the first missing program, before anything is built, and says where the
/// blueprint's TeX half will run (`None` when the blueprint is left out).
pub(crate) fn check_tools(blueprint: bool) -> Result<Option<TexHost>, XtaskError> {
    let host = if blueprint { Some(blueprint_tools()?) } else { None };
    if !is_installed("quarto", "--version") {
        return Err(XtaskError::MissingTool { tool: "quarto", hint: QUARTO_HINT });
    }
    Ok(host)
}

fn blueprint_tools() -> Result<TexHost, XtaskError> {
    if !is_installed(&bash(), "--version") {
        return Err(XtaskError::MissingTool { tool: "bash", hint: REPORTS_ONLY });
    }
    if !is_installed(LAKE.0, LAKE.1) {
        return Err(XtaskError::MissingTool { tool: LAKE.0, hint: REPORTS_ONLY });
    }
    let missing = TEX_TOOLS.iter().find(|(tool, version_flag)| !is_installed(tool, version_flag));
    // WSL is looked at only when TeX is missing here: looking starts each distribution.
    let Some(&(tool, _)) = missing else {
        return Ok(TexHost::Here);
    };
    wsl::distro_with_tex().map(TexHost::Wsl).ok_or(XtaskError::MissingTool { tool, hint: TEX_HINT })
}

/// Builds the blueprint: `docs/blueprint/print/print.pdf` and `docs/blueprint/web/`, then the
/// name checks.
pub(crate) fn blueprint(root: &Path, host: &TexHost) -> Result<(), XtaskError> {
    let (bash, script) = (bash(), "docs/blueprint/build.sh");
    let TexHost::Wsl(distro) = host else {
        return Step { name: "blueprint", words: &[&bash, script], hint: BLUEPRINT_HINT }
            .run_in(root);
    };
    // Forward slashes, so no shell between here and wslpath reads a backslash as an escape.
    let windows_path = root.to_string_lossy().replace('\\', "/");
    let tex = wsl::tex_script();
    let words = ["wsl.exe", "-d", distro, "-e", "bash", "-lc", &tex, "bash", &windows_path];
    Step { name: "blueprint, TeX half in WSL", words: &words, hint: BLUEPRINT_HINT }
        .run_in(root)?;
    Step { name: "blueprint, name checks", words: &[&bash, script, "check"], hint: BLUEPRINT_HINT }
        .run_in(root)
}

/// Renders the Quarto reports into `reports/_output/`.
pub(crate) fn reports(root: &Path) -> Result<(), XtaskError> {
    Step { name: "reports", words: &["quarto", "render", "reports"], hint: JUPYTER_HINT }
        .run_in(root)
}
