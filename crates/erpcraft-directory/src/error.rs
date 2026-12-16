// SPDX-License-Identifier: AGPL-3.0-only
//! What can go wrong, told apart so a caller can answer "wrong user name or password" to one,
//! "the directory is unavailable" to another, and tell an administrator what to change for a
//! third.
//!
//! No text here holds a password, the user name typed, a person's DN or an id, nor any text the
//! directory sent with an answer: only result codes, the server as configured and the TLS
//! library's own words.

use std::fmt;
use std::io;

use thiserror::Error;

/// Every failure of a sign-in or of reading an account's state.
#[derive(Debug, Error)]
pub enum DirectoryError {
    /// The person's own doing, or unknown to them: the answer is "wrong user name or password".
    #[error("the sign-in was refused: {0}")]
    Refused(Refusal),
    /// No server answered in time, or each said it is busy or unavailable: try again later.
    #[error("the directory is unavailable: {0}")]
    Unavailable(Failures),
    /// Something an administrator must change: the service account, the base, the certificates.
    #[error("the directory is set up wrongly: {0}")]
    Misconfigured(Failures),
}

/// Why a sign-in was refused, for the log only: the person is told the same for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refusal {
    /// The user name is empty or longer than 256 characters.
    #[error("the user name is empty or too long")]
    BadUserName,
    /// The password is empty: many directories take a bind with no password as anonymous.
    #[error("the password is empty")]
    EmptyPassword,
    /// The password holds a NUL, or is longer than any directory takes.
    #[error("the password is not one a directory takes")]
    BadPassword,
    /// No entry below the base has this user name.
    #[error("no account has this user name")]
    UnknownName,
    /// Several entries have this user name; none is taken.
    #[error("several accounts have this user name")]
    Ambiguous,
    /// The directory refused the password.
    #[error("the password is wrong")]
    WrongPassword,
    /// The account is disabled.
    #[error("the account is disabled")]
    Disabled,
    /// The account has expired.
    #[error("the account has expired")]
    Expired,
    /// The account is locked.
    #[error("the account is locked")]
    Locked,
    /// The password has expired, or must be changed before the account is used.
    #[error("the password must be changed first")]
    MustChangePassword,
    /// The account may not sign in now or from here (Active Directory's hours or workstations).
    #[error("the account may not sign in now")]
    NotPermitted,
    /// The account's state could not be read after the bind: taken as closed.
    #[error("the account's state could not be read")]
    StateUnreadable,
}

/// One server's failure, for the log and for `erpcraft-admin sign-in-directory check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFailure {
    /// The server as configured (`host` or `host:port`).
    pub server: String,
    /// What went wrong there.
    pub problem: Problem,
}

/// Each server's failure, in the order they were tried.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Failures(pub Vec<ServerFailure>);

impl Failures {
    /// Whether any server failed only for now (out of reach, slow, busy), not because something
    /// is set up wrongly.
    pub fn any_unavailable(&self) -> bool {
        self.0.iter().any(|failure| failure.problem.is_unavailable())
    }
}

impl fmt::Display for Failures {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return formatter.write_str("no server was tried");
        }
        for (number, failure) in self.0.iter().enumerate() {
            if number > 0 {
                formatter.write_str("; ")?;
            }
            write!(formatter, "{}: {}", failure.server, failure.problem)?;
        }
        Ok(())
    }
}

/// What was being done when a server failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Connecting: TCP, StartTLS and the TLS handshake.
    Connect,
    /// Signing in as the service account.
    ServiceBind,
    /// Looking the person or the base up.
    Search,
    /// Checking the person's password.
    UserBind,
    /// The whole sign-in, which has a time limit of its own.
    Total,
}

impl fmt::Display for Step {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Connect => "connecting",
            Self::ServiceBind => "signing in as the service account",
            Self::Search => "searching",
            Self::UserBind => "checking the password",
            Self::Total => "the sign-in as a whole",
        })
    }
}

/// What went wrong at one server.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Problem {
    /// The directory names no server.
    #[error("no server is configured")]
    NoServers,
    /// The server is not written as `host` or `host:port`.
    #[error("the server is not written as host or host:port")]
    BadServer,
    /// The CA certificates given could not be read as PEM certificates.
    #[error("the CA certificates could not be read: {0}")]
    BadCertificates(String),
    /// No TCP connection: the name does not resolve, nothing listens, or a firewall is in the way.
    #[error("the server could not be reached ({0:?})")]
    Unreachable(io::ErrorKind),
    /// No answer within the time limit.
    #[error("no answer in time while {0}")]
    TimedOut(Step),
    /// The TLS handshake failed: the certificate is not trusted or not for this host name, or the
    /// server does not speak TLS on this port.
    #[error("the TLS handshake failed ({0})")]
    Tls(String),
    /// The server refused StartTLS with this result code; nothing else was sent.
    #[error("the server refused StartTLS (result code {0})")]
    StartTlsRefused(u32),
    /// The connection ended, or the server sent what is not LDAP.
    #[error("the connection was lost while {0}")]
    ConnectionLost(Step),
    /// The server answered `busy` (51).
    #[error("the server is busy (while {0})")]
    Busy(Step),
    /// The server answered `unavailable` (52).
    #[error("the server is unavailable (while {0})")]
    Unavailable(Step),
    /// The service account was refused, with this result code.
    #[error("the service account was refused (result code {0})")]
    ServiceRefused(u32),
    /// The base DN does not exist on the server.
    #[error("the base DN does not exist")]
    BaseMissing,
    /// The server sent a referral elsewhere instead of an answer; referrals are never followed.
    #[error("the server answered with a referral while {0}; referrals are not followed")]
    Referral(Step),
    /// The person's entry has no usable stable id.
    #[error("the entry has no usable stable id")]
    NoStableId,
    /// An answer this crate does not expect, with its result code.
    #[error("unexpected result code {code} while {step}")]
    Unexpected {
        /// What was being done.
        step: Step,
        /// The LDAP result code.
        code: u32,
    },
    /// An answer that could not be read.
    #[error("an answer could not be read while {0}")]
    NotUnderstood(Step),
    /// A check left this server out: one before it refused the service account.
    #[error("not tried, since the service account was refused before")]
    NotTried,
}

impl Problem {
    /// Whether the server failed only for now, so another may answer, and the failure is not one
    /// an administrator must fix.
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Unreachable(_)
                | Self::TimedOut(_)
                | Self::ConnectionLost(_)
                | Self::Busy(_)
                | Self::Unavailable(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_name_each_server_in_turn() {
        let failures = Failures(vec![
            ServerFailure { server: "dc1.example.com".into(), problem: Problem::BaseMissing },
            ServerFailure {
                server: "dc2.example.com:3269".into(),
                problem: Problem::TimedOut(Step::Connect),
            },
        ]);
        assert_eq!(
            failures.to_string(),
            "dc1.example.com: the base DN does not exist; dc2.example.com:3269: no answer in time \
             while connecting"
        );
        assert!(failures.any_unavailable());
        assert!(!Failures(failures.0[..1].to_vec()).any_unavailable());
    }
}
