// SPDX-License-Identifier: AGPL-3.0-only
//! Where a password is typed: [`Terminal`], so tests supply their own, and [`SystemTerminal`],
//! the process's own standard input and terminal.

use std::io::{self, BufRead, IsTerminal};

/// What reading a new password needs from the outside world.
pub trait Terminal {
    /// `true` when standard input is a terminal someone types at.
    fn stdin_is_terminal(&self) -> bool;

    /// Shows `prompt` on the terminal and reads one line typed there without echo, without its
    /// line ending.
    ///
    /// # Errors
    /// The terminal could not be opened, read or set to hide what is typed.
    fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String>;

    /// One line of standard input, with its line ending; `None` when standard input ends before
    /// any byte of it.
    ///
    /// # Errors
    /// Standard input could not be read, or the line is not UTF-8.
    fn read_stdin_line(&mut self) -> io::Result<Option<String>>;
}

/// The process's own standard input and terminal. The prompt goes to the terminal itself (the
/// controlling terminal on Unix, the console on Windows), never to standard output, which holds
/// results only.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemTerminal;

impl Terminal for SystemTerminal {
    fn stdin_is_terminal(&self) -> bool {
        io::stdin().is_terminal()
    }

    fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String> {
        rpassword::prompt_password(prompt)
    }

    fn read_stdin_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        let read = io::stdin().lock().read_line(&mut line)?;
        Ok((read != 0).then_some(line))
    }
}
