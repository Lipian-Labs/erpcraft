// SPDX-License-Identifier: AGPL-3.0-only
//! Where a password is typed: [`Terminal`], so tests supply their own, and [`SystemTerminal`],
//! the process's own standard input and terminal.

use std::io::{self, BufRead, IsTerminal};

/// The longest password in bytes, as erpcraft-auth's policy has it; a longer line is refused
/// while it is read, so a stream that never ends a line cannot fill memory.
const MAX_PASSWORD_BYTES: u64 = 512;
/// The longest line read: the longest password and its line ending (`\r\n`), plus one byte that
/// shows the line is longer than that.
const MAX_LINE_BYTES: u64 = MAX_PASSWORD_BYTES + 3;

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
        read_bounded_line(io::stdin().lock())
    }
}

/// One line of `input`, with its line ending; `None` when `input` ends before any byte.
///
/// # Errors
/// `input` could not be read, the line is not UTF-8, or it is longer than a password may be.
fn read_bounded_line(input: impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    let read = input.take(MAX_LINE_BYTES).read_line(&mut line)?;
    let is_cut_short = u64::try_from(read).is_ok_and(|read| read >= MAX_LINE_BYTES);
    if is_cut_short && !line.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the line on standard input is longer than a password may be",
        ));
    }
    Ok((read != 0).then_some(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGEST: usize = 512;

    fn read(text: &str) -> io::Result<Option<String>> {
        read_bounded_line(text.as_bytes())
    }

    #[test]
    fn the_longest_password_is_read_with_either_line_ending() {
        let password = "p".repeat(LONGEST);
        for ending in ["\n", "\r\n", ""] {
            let line = format!("{password}{ending}");
            assert_eq!(read(&line).expect("read"), Some(line.clone()), "{ending:?}");
        }
    }

    #[test]
    fn a_line_longer_than_a_password_may_be_is_refused() {
        for text in ["p".repeat(LONGEST + 3), format!("{}\n", "p".repeat(LONGEST + 3))] {
            let error = read(&text).expect_err("too long");
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn only_the_first_line_is_read_and_no_input_is_none() {
        assert_eq!(read("first\nsecond\n").expect("read"), Some("first\n".to_owned()));
        assert_eq!(read("").expect("read"), None);
    }
}
