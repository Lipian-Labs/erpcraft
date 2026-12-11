// SPDX-License-Identifier: AGPL-3.0-only
//! ERPCraft's task runner, run as `cargo xtask <task>` (the alias is in `.cargo/config.toml`).
//!
//! One task so far: `docs`, which builds the docs site and can serve it (`xtask/README.md`).

mod docs;
mod error;
mod output;

use std::process::ExitCode;

use error::XtaskError;

const USAGE: &str = "\
usage: cargo xtask <task>

tasks:
  docs    build the docs site in site/, and serve it with --serve
          (cargo xtask docs --help)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Failing either way: if the reason can't be written, the status still says so.
            let _written = output::complain(&format!("xtask: {error}"));
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), XtaskError> {
    match args.split_first() {
        Some((task, rest)) if task == "docs" => docs::run(rest),
        Some((task, _)) if task == "--help" || task == "-h" => output::say(USAGE),
        Some((task, _)) => Err(XtaskError::Usage(format!("no task named {task:?}\n{USAGE}"))),
        None => Err(XtaskError::Usage(USAGE.to_owned())),
    }
}
