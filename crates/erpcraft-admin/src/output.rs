// SPDX-License-Identifier: AGPL-3.0-only
//! The one place the program writes: results as plain lines on standard output, errors on
//! standard error with their causes and Postgres' hint. The writers are passed in, so tests read
//! what was written.

use std::error::Error;
use std::io::{self, Write};

use sqlx::postgres::PgDatabaseError;

/// Where results and errors go.
pub struct Output<'io> {
    out: &'io mut dyn Write,
    err: &'io mut dyn Write,
}

impl<'io> Output<'io> {
    /// Results to `out`, errors to `err`.
    pub fn new(out: &'io mut dyn Write, err: &'io mut dyn Write) -> Self {
        Self { out, err }
    }

    /// Writes one result line.
    ///
    /// # Errors
    /// Standard output could not be written.
    pub fn line(&mut self, text: &str) -> io::Result<()> {
        writeln!(self.out, "{text}")
    }

    /// Writes text as it is (the usage, which ends with its own newline).
    ///
    /// # Errors
    /// Standard output could not be written.
    pub fn text(&mut self, text: &str) -> io::Result<()> {
        self.out.write_all(text.as_bytes())?;
        self.out.flush()
    }

    /// Writes `error` to standard error: its message, each cause that adds something, and the
    /// first hint Postgres gave, then `advice` if any.
    ///
    /// # Errors
    /// Standard error could not be written.
    pub fn error(&mut self, error: &(dyn Error + 'static), advice: Option<&str>) -> io::Result<()> {
        let mut shown = error.to_string();
        writeln!(self.err, "error: {shown}")?;
        let mut hint = postgres_hint(error);
        let mut cause = error.source();
        while let Some(current) = cause {
            let text = current.to_string();
            // sqlx repeats the database's message in its own and again as its source.
            if !shown.contains(&text) {
                writeln!(self.err, "  caused by: {text}")?;
            }
            hint = hint.or_else(|| postgres_hint(current));
            shown = text;
            cause = current.source();
        }
        if let Some(hint) = hint {
            writeln!(self.err, "  hint: {hint}")?;
        }
        if let Some(advice) = advice {
            writeln!(self.err, "{advice}")?;
        }
        self.err.flush()
    }
}

/// The hint Postgres attached to `error`, if it is a Postgres error or sqlx's error holding one.
fn postgres_hint(error: &(dyn Error + 'static)) -> Option<String> {
    let database = match error.downcast_ref::<sqlx::Error>() {
        Some(sqlx_error) => sqlx_error.as_database_error()?.try_downcast_ref::<PgDatabaseError>(),
        None => error.downcast_ref::<PgDatabaseError>(),
    };
    database?.hint().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use super::*;

    /// An error with an optional cause, for the chain.
    #[derive(Debug)]
    struct Layer(&'static str, Option<Box<Layer>>);

    impl fmt::Display for Layer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.0)
        }
    }

    impl Error for Layer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            self.1.as_deref().map(|layer| layer as &(dyn Error + 'static))
        }
    }

    fn written(error: &(dyn Error + 'static), advice: Option<&str>) -> (String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        Output::new(&mut out, &mut err).error(error, advice).expect("write to memory");
        (String::from_utf8(out).expect("utf-8"), String::from_utf8(err).expect("utf-8"))
    }

    #[test]
    fn an_error_goes_to_standard_error_with_its_causes() {
        let cause = Layer("connection refused", None);
        let error = Layer("could not connect", Some(Box::new(cause)));
        let (out, err) = written(&error, Some("see --help"));
        assert_eq!(out, "");
        assert_eq!(err, "error: could not connect\n  caused by: connection refused\nsee --help\n");
    }

    #[test]
    fn a_cause_the_message_already_holds_is_not_repeated() {
        let cause = Layer("permission denied", None);
        let error = Layer("while executing migrations: permission denied", Some(Box::new(cause)));
        let (_, err) = written(&error, None);
        assert_eq!(err, "error: while executing migrations: permission denied\n");
    }

    #[test]
    fn results_go_to_standard_output_one_per_line() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut output = Output::new(&mut out, &mut err);
        output.line("1 Acme").expect("write");
        output.line("2 Beta").expect("write");
        assert_eq!(String::from_utf8(out).expect("utf-8"), "1 Acme\n2 Beta\n");
        assert!(err.is_empty());
    }
}
