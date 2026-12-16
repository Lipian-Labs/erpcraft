// SPDX-License-Identifier: AGPL-3.0-only
//! [`DirectoryClient`]: the calls a server makes, with their time limits and their clock.

use std::time::Duration;

use crate::account::{AccountState, DirectoryAccount};
use crate::attempt::{Answer, Context, Task, across_servers, everywhere};
use crate::check::{CheckReport, run_check};
use crate::connection::Opening;
use crate::error::{DirectoryError, Problem, Refusal, Step};
use crate::id;
use crate::settings::{Access, Credentials, Directory};
use crate::time::Clock;
use crate::tls;

/// The longest user name taken, in characters.
const MAX_USER_NAME_CHARS: usize = 256;

/// The longest password taken, in bytes: longer than any directory takes.
const MAX_PASSWORD_BYTES: usize = 1_024;

/// How long each part of a call may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// To connect to one server: TCP, StartTLS and the TLS handshake.
    pub connect: Duration,
    /// Each operation: a bind, or a search, whose time limit starts again with each entry the
    /// server sends.
    pub operation: Duration,
    /// The whole call, every server included.
    pub total: Duration,
}

impl Default for Limits {
    /// 5 s to connect, 5 s an operation, 15 s in all.
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            operation: Duration::from_secs(5),
            total: Duration::from_secs(15),
        }
    }
}

/// The client of every directory. It keeps no connection between calls, so it is cheap to clone
/// and to share.
#[derive(Debug, Clone, Default)]
pub struct DirectoryClient {
    limits: Limits,
    clock: Clock,
}

impl DirectoryClient {
    /// A client with the usual limits and the system's clock.
    pub fn new() -> Self {
        Self::default()
    }

    /// A client with `limits` and the system's clock.
    pub fn with_limits(limits: Limits) -> Self {
        Self { limits, clock: Clock::System }
    }

    /// The same client, reading the time from `clock`.
    #[must_use]
    pub fn with_clock(self, clock: Clock) -> Self {
        Self { clock, ..self }
    }

    /// The limits this client keeps.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Signs `credentials` in at `directory`: finds the entry with the service account, binds as
    /// it with the password, and refuses a disabled or expired account.
    ///
    /// # Errors
    /// [`DirectoryError::Refused`] for anything the person did or cannot know (no such name,
    /// several, a wrong, empty or over-long password, a closed account),
    /// [`DirectoryError::Unavailable`] when no server could answer, and
    /// [`DirectoryError::Misconfigured`] for what an administrator must change.
    pub async fn sign_in(
        &self,
        directory: &Directory,
        access: &Access,
        credentials: Credentials<'_>,
    ) -> Result<DirectoryAccount, DirectoryError> {
        refuse_early(credentials).map_err(DirectoryError::Refused)?;
        let tls = tls::connector(access.ca_pem.as_deref())
            .map_err(|problem| DirectoryError::Misconfigured(everywhere(problem)))?;
        let context = self.context(directory, access, &tls);
        match across_servers(&context, Task::SignIn(credentials)).await? {
            Answer::Account(account) => Ok(account),
            Answer::State(_) => Err(wrong_answer()),
        }
    }

    /// What `directory` says of the account whose stable id is `id`, for a refresh: disabled,
    /// expired and locked all count, and a value that cannot be read counts as closed.
    ///
    /// # Errors
    /// [`DirectoryError::Unavailable`] or [`DirectoryError::Misconfigured`]; never `Refused`.
    pub async fn account_state(
        &self,
        directory: &Directory,
        access: &Access,
        id: &str,
    ) -> Result<AccountState, DirectoryError> {
        let Some(id_bytes) = id::id_bytes(directory.kind, id) else {
            // No entry can have an id of this shape.
            return Ok(AccountState::Missing);
        };
        let tls = tls::connector(access.ca_pem.as_deref())
            .map_err(|problem| DirectoryError::Misconfigured(everywhere(problem)))?;
        let context = self.context(directory, access, &tls);
        match across_servers(&context, Task::State(&id_bytes)).await? {
            Answer::State(state) => Ok(state),
            Answer::Account(_) => Err(wrong_answer()),
        }
    }

    /// Tries every server of `directory` in turn and says what works, and with `user_name` what
    /// the directory says of that person; for `erpcraft-admin sign-in-directory check`. No
    /// password but the service account's is sent.
    pub async fn check(
        &self,
        directory: &Directory,
        access: &Access,
        user_name: Option<&str>,
    ) -> CheckReport {
        let tls = match tls::connector(access.ca_pem.as_deref()) {
            Ok(tls) => tls,
            Err(problem) => return CheckReport::failed_everywhere(directory, &problem),
        };
        run_check(&self.context(directory, access, &tls), user_name).await
    }

    fn context<'a>(
        &self,
        directory: &'a Directory,
        access: &'a Access,
        tls: &'a native_tls::TlsConnector,
    ) -> Context<'a> {
        let opening = Opening {
            security: directory.security,
            tls,
            connect: self.limits.connect,
            operation: self.limits.operation,
        };
        Context { directory, access, opening, total: self.limits.total, now: self.clock.now() }
    }
}

/// Whether a sign-in asks a directory about `name` at all: not blank, and at most 256 characters.
pub fn is_user_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MAX_USER_NAME_CHARS
}

/// What is refused before any connection: no directory is asked about these.
fn refuse_early(credentials: Credentials<'_>) -> Result<(), Refusal> {
    if !is_user_name(credentials.user_name) {
        return Err(Refusal::BadUserName);
    }
    let password = credentials.password.expose();
    if password.is_empty() {
        return Err(Refusal::EmptyPassword);
    }
    if password.contains('\0') || password.len() > MAX_PASSWORD_BYTES {
        return Err(Refusal::BadPassword);
    }
    Ok(())
}

/// A server's answer of the wrong kind: cannot happen, and is never taken as a success.
fn wrong_answer() -> DirectoryError {
    DirectoryError::Misconfigured(everywhere(Problem::NotUnderstood(Step::Total)))
}

#[cfg(test)]
mod tests {
    use erpcraft_secrets::Secret;

    use super::*;

    #[test]
    fn empty_and_strange_credentials_never_reach_a_directory() {
        let password = |text: &str| Secret::new(text.to_owned());
        let (long_name, long_password) = ("é".repeat(257), "x".repeat(1_025));
        for (name, secret, refusal) in [
            ("", password("pw"), Refusal::BadUserName),
            ("  ", password("pw"), Refusal::BadUserName),
            (long_name.as_str(), password("pw"), Refusal::BadUserName),
            ("ana", password(""), Refusal::EmptyPassword),
            ("ana", password("p\0w"), Refusal::BadPassword),
            ("ana", password(&long_password), Refusal::BadPassword),
        ] {
            let credentials = Credentials { user_name: name, password: &secret };
            assert_eq!(refuse_early(credentials), Err(refusal), "{name:?}");
        }
        let fine = password(" ");
        let longest = "é".repeat(256);
        assert_eq!(refuse_early(Credentials { user_name: &longest, password: &fine }), Ok(()));
    }
}
