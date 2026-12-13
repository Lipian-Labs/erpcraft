// SPDX-License-Identifier: AGPL-3.0-only
//! Reading a new user's password: typed twice at a terminal without echo, or, for a script, the
//! first line of standard input. Never an argument or an environment variable: both are visible
//! to other processes and kept in shell histories. The policy is checked later, with the hashing,
//! by erpcraft-auth, as the server checks it.

use std::io;

use erpcraft_auth::password::Password;
use thiserror::Error;
use zeroize::Zeroizing;

use super::terminal::Terminal;

/// The first prompt.
pub const PROMPT: &str = "Password: ";
/// The prompt for the same password again.
pub const CONFIRM_PROMPT: &str = "Password again: ";

/// Why no password was read. None of them repeats what was typed.
#[derive(Debug, Error)]
pub enum PasswordError {
    /// The terminal or standard input could not be read.
    #[error("the password could not be read")]
    Read(#[source] io::Error),
    /// Standard input ended before a line.
    #[error("standard input is not a terminal and held no password line")]
    NoInput,
    /// The two entries at the terminal differ.
    #[error("the two passwords typed differ")]
    Mismatch,
}

/// Reads a new password from `terminal`: twice at the prompt when standard input is a
/// terminal, else one line of standard input. Only the line ending is taken off: spaces are part
/// of a password.
///
/// # Errors
/// [`PasswordError`].
pub fn read_new_password(terminal: &mut dyn Terminal) -> Result<Password, PasswordError> {
    if !terminal.stdin_is_terminal() {
        let line = terminal.read_stdin_line().map_err(PasswordError::Read)?;
        let mut line = Zeroizing::new(line.ok_or(PasswordError::NoInput)?);
        strip_line_ending(&mut line);
        return Ok(Password::new(std::mem::take(&mut *line)));
    }
    let mut first = Zeroizing::new(terminal.prompt_hidden(PROMPT).map_err(PasswordError::Read)?);
    let mut again =
        Zeroizing::new(terminal.prompt_hidden(CONFIRM_PROMPT).map_err(PasswordError::Read)?);
    strip_line_ending(&mut first);
    strip_line_ending(&mut again);
    if *first != *again {
        return Err(PasswordError::Mismatch);
    }
    Ok(Password::new(std::mem::take(&mut *first)))
}

/// Takes one `\n` or `\r\n` off the end of `line`.
fn strip_line_ending(line: &mut String) {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use erpcraft_auth::password::PolicyViolation;

    use super::*;

    /// A terminal that answers from a script and records the prompts shown.
    struct FakeTerminal {
        is_terminal: bool,
        typed: VecDeque<io::Result<String>>,
        stdin: Option<io::Result<Option<String>>>,
        prompts: Vec<String>,
    }

    impl FakeTerminal {
        fn typing(entries: &[&str]) -> Self {
            Self {
                is_terminal: true,
                typed: entries.iter().map(|entry| Ok((*entry).to_owned())).collect(),
                stdin: None,
                prompts: Vec::new(),
            }
        }

        fn piped(line: Option<&str>) -> Self {
            Self {
                is_terminal: false,
                typed: VecDeque::new(),
                stdin: Some(Ok(line.map(str::to_owned))),
                prompts: Vec::new(),
            }
        }
    }

    impl Terminal for FakeTerminal {
        fn stdin_is_terminal(&self) -> bool {
            self.is_terminal
        }

        fn prompt_hidden(&mut self, prompt: &str) -> io::Result<String> {
            self.prompts.push(prompt.to_owned());
            self.typed.pop_front().expect("the test types enough entries")
        }

        fn read_stdin_line(&mut self) -> io::Result<Option<String>> {
            self.stdin.take().expect("standard input is read once")
        }
    }

    const TYPED: &str = "correct horse battery staple";

    /// The password's policy outcome, the one thing a test can observe of a `Password`.
    fn policy(password: &Password) -> Result<(), PolicyViolation> {
        password.check_policy()
    }

    #[test]
    fn a_terminal_asks_twice_and_takes_matching_entries() {
        let mut terminal = FakeTerminal::typing(&[TYPED, TYPED]);
        let password = read_new_password(&mut terminal).expect("matching entries");
        assert_eq!(policy(&password), Ok(()));
        assert_eq!(terminal.prompts, [PROMPT, CONFIRM_PROMPT]);
        assert!(terminal.stdin.is_none(), "standard input is not read");
    }

    #[test]
    fn different_entries_are_refused() {
        let mut terminal = FakeTerminal::typing(&[TYPED, "correct horse battery stapler"]);
        let error = read_new_password(&mut terminal).unwrap_err();
        assert!(matches!(error, PasswordError::Mismatch), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("horse"));
    }

    #[test]
    fn a_terminal_failure_keeps_its_cause() {
        let mut terminal = FakeTerminal::typing(&[]);
        terminal.typed.push_back(Err(io::Error::from(io::ErrorKind::BrokenPipe)));
        let error = read_new_password(&mut terminal).unwrap_err();
        let PasswordError::Read(cause) = error else { panic!("not a read error") };
        assert_eq!(cause.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn piped_input_gives_its_first_line_without_the_line_ending() {
        // Twelve characters with the trailing space, eleven without it: the space must stay.
        for line in ["abcdefghijk \n", "abcdefghijk \r\n", "abcdefghijk "] {
            let mut terminal = FakeTerminal::piped(Some(line));
            let password = read_new_password(&mut terminal).expect("a line");
            assert_eq!(policy(&password), Ok(()), "{line:?}");
            assert!(terminal.prompts.is_empty(), "nothing is prompted");
        }
    }

    #[test]
    fn piped_input_loses_only_one_line_ending() {
        // Eleven characters and a carriage return left inside: twelve, so the policy passes
        // only if the inner `\r` stays.
        let mut terminal = FakeTerminal::piped(Some("abcdefghijk\r\r\n"));
        let password = read_new_password(&mut terminal).expect("a line");
        assert_eq!(policy(&password), Ok(()));
    }

    #[test]
    fn an_empty_line_is_read_as_an_empty_password_for_the_policy_to_refuse() {
        let mut terminal = FakeTerminal::piped(Some("\n"));
        let password = read_new_password(&mut terminal).expect("a line");
        assert!(matches!(policy(&password), Err(PolicyViolation::TooShort { .. })));
    }

    #[test]
    fn piped_input_that_ends_at_once_is_refused() {
        let mut terminal = FakeTerminal::piped(None);
        let error = read_new_password(&mut terminal).unwrap_err();
        assert!(matches!(error, PasswordError::NoInput), "{error:?}");
    }
}
