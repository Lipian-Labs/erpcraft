// SPDX-License-Identifier: AGPL-3.0-only
//! What the task runner tells the person running it.

use std::io::{ErrorKind, Write};

use crate::error::XtaskError;

/// Writes a line to standard output. A closed pipe is not an error: whoever was reading has
/// stopped (`cargo xtask docs --help | head`). Any other failure is, since the line was owed.
pub(crate) fn say(line: &str) -> Result<(), XtaskError> {
    match writeln!(std::io::stdout().lock(), "{line}") {
        Err(source) if source.kind() != ErrorKind::BrokenPipe => Err(XtaskError::Output(source)),
        _ => Ok(()),
    }
}

/// Writes a line to standard error, and says whether it was written. This is where errors are
/// reported, so a failure here has nowhere else to go: the caller's exit status carries it.
pub(crate) fn complain(line: &str) -> bool {
    writeln!(std::io::stderr().lock(), "{line}").is_ok()
}
