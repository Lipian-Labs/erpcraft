// SPDX-License-Identifier: AGPL-3.0-only
//! The `docs` task from start to finish.

use std::path::{Path, PathBuf};

use super::options::{HELP, Options};
use super::{assemble, build, serve, site_build};
use crate::error::XtaskError;
use crate::output::say;

/// The repository's root: the folder above this crate's.
fn repository() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().unwrap_or(manifest).to_path_buf()
}

/// Runs `cargo xtask docs` with `args`, the words after `docs`.
pub(crate) fn run(args: &[String]) -> Result<(), XtaskError> {
    let options = Options::parse(args)?;
    if options.help {
        return say(HELP);
    }
    let root = repository();
    site_build::check_tools()?;
    if options.build {
        if let Some(host) = build::check_tools(options.blueprint)? {
            build::blueprint(&root, &host)?;
        }
        build::reports(&root)?;
    }
    let site = assemble::assemble(&root, options.blueprint)?;
    say(&format!("docs site in {}", site.display()))?;
    if options.serve {
        serve::serve(&site, options.port)?;
    } else {
        let blueprint = if options.blueprint { "" } else { " --reports-only" };
        say(&format!("serve it with: cargo xtask docs{blueprint} --assemble-only --serve"))?;
    }
    Ok(())
}
