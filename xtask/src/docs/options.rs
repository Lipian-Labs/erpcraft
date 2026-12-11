// SPDX-License-Identifier: AGPL-3.0-only
//! The `docs` task's command line.

use crate::error::XtaskError;

/// The port the site is served on unless `--port` says otherwise.
pub(crate) const DEFAULT_PORT: u16 = 8000;

pub(crate) const HELP: &str = "\
usage: cargo xtask docs [--reports-only] [--assemble-only] [--serve] [--port N]

Builds the docs site in site/: the blueprint (docs/blueprint/build.sh), the Quarto reports
(quarto render reports), then the pages in the Lipian Labs website's shell (the Astro project
in docs/site, built with npm: it needs Node.js 22.23.4 or later).

  --reports-only    leave the blueprint out: for a machine without TeX and leanblueprint
  --assemble-only   run neither the blueprint build nor Quarto; build the pages from what
                    they made before
  --serve           then serve site/ at http://127.0.0.1:8000/erpcraft/ until Ctrl-C
  --port N          the port to serve on (default 8000)

Set QUARTO_PYTHON to choose the Python 3 Quarto runs the reports with (it needs nbclient,
nbformat and ipykernel).";

/// What `cargo xtask docs` was asked to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Options {
    /// Run the blueprint build and Quarto; `false` with `--assemble-only`.
    pub(crate) build: bool,
    /// Include the blueprint; `false` with `--reports-only`.
    pub(crate) blueprint: bool,
    /// Serve the site once it is built.
    pub(crate) serve: bool,
    /// The port to serve on.
    pub(crate) port: u16,
    /// Print [`HELP`] and do nothing else.
    pub(crate) help: bool,
}

impl Options {
    /// Reads the words after `docs`.
    pub(crate) fn parse(args: &[String]) -> Result<Self, XtaskError> {
        let mut options =
            Self { build: true, blueprint: true, serve: false, port: DEFAULT_PORT, help: false };
        let mut words = args.iter();
        while let Some(word) = words.next() {
            match word.as_str() {
                "--reports-only" => options.blueprint = false,
                "--assemble-only" => options.build = false,
                "--serve" => options.serve = true,
                "--port" => options.port = port(words.next())?,
                "--help" | "-h" => options.help = true,
                other => {
                    return Err(XtaskError::Usage(format!("unknown option {other:?}\n{HELP}")));
                }
            }
        }
        Ok(options)
    }
}

/// The port given after `--port`.
fn port(word: Option<&String>) -> Result<u16, XtaskError> {
    word.and_then(|word| word.parse::<u16>().ok())
        .filter(|&port| port != 0)
        .ok_or_else(|| XtaskError::Usage("--port needs a number from 1 to 65535".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Result<Options, XtaskError> {
        Options::parse(&words.iter().map(|&word| word.to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn no_options_builds_everything_and_does_not_serve() {
        let options = parse(&[]).unwrap();
        assert!(options.build && options.blueprint && !options.serve && !options.help);
        assert_eq!(options.port, DEFAULT_PORT);
    }

    #[test]
    fn each_option_sets_its_own_field() {
        let options = parse(&["--reports-only", "--serve", "--port", "9001"]).unwrap();
        assert!(options.build && !options.blueprint && options.serve);
        assert_eq!(options.port, 9001);
        assert!(!parse(&["--assemble-only"]).unwrap().build);
        assert!(parse(&["-h"]).unwrap().help);
    }

    #[test]
    fn a_bad_port_or_an_unknown_option_is_a_usage_error() {
        for words in [&["--port"][..], &["--port", "0"], &["--port", "70000"], &["--fast"]] {
            assert!(matches!(parse(words), Err(XtaskError::Usage(_))), "{words:?}");
        }
    }
}
