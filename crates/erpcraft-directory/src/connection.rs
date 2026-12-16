// SPDX-License-Identifier: AGPL-3.0-only
//! One connection to one server, through ldap3: open it (TLS always), bind, search. Each call has
//! its time limit; the whole sign-in has another, kept by the caller.
//!
//! ldap3 runs each connection as a task of its own (`LdapConnAsync::drive`). The task ends by
//! itself when every handle is dropped, but not while it is stuck writing to a server that does
//! not read, so [`Connection`] aborts it when dropped.

use std::time::Duration;

use ldap3::controls::RawControl;
use ldap3::result::LdapError;
use ldap3::{DerefAliases, Ldap, LdapConnAsync, LdapConnSettings, Scope, SearchOptions};
use native_tls::TlsConnector;
use tokio::task::JoinHandle;

use crate::code::{self, SIZE_LIMIT_EXCEEDED, SUCCESS};
use crate::entry::Entry;
use crate::error::{Problem, Step};
use crate::kind::Security;
use crate::rights::GET_EFFECTIVE_RIGHTS;
use crate::server::Target;

/// The most entries asked of one search: two are enough to know a name is not one person's.
const MAX_ENTRIES: i32 = 2;

/// The most referrals (search result references) passed over in one search before the answer
/// counts as not understood. They are never followed.
const MAX_REFERENCES: usize = 64;

/// The server's own limit on a search, in seconds; ours is the operation's time limit.
const SEARCH_TIME_LIMIT_SECS: i32 = 5;

/// What a connection is opened with.
pub(crate) struct Opening<'a> {
    /// LDAPS or StartTLS.
    pub(crate) security: Security,
    /// The TLS connector: whose certificates are trusted.
    pub(crate) tls: &'a TlsConnector,
    /// The time to connect, StartTLS and the handshake included.
    pub(crate) connect: Duration,
    /// The time each operation may take.
    pub(crate) operation: Duration,
}

/// An open connection.
pub(crate) struct Connection {
    ldap: Ldap,
    task: JoinHandle<Result<(), LdapError>>,
    operation: Duration,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a search found.
pub(crate) enum Found {
    /// No entry, and the server searched to the end.
    Nobody,
    /// Exactly one entry, and the server searched to the end.
    One(Entry),
    /// Two entries or more, or a search the server cut short at its own size limit: whatever came
    /// before that proves neither that a name is one person's nor that an account is gone.
    Several,
}

impl Connection {
    /// A connection to `target`, encrypted before anything else is sent: LDAPS, or StartTLS as
    /// the first request, whose refusal ends the connection.
    pub(crate) async fn open(target: &Target, opening: &Opening<'_>) -> Result<Self, Problem> {
        let settings = LdapConnSettings::new()
            .set_conn_timeout(opening.connect)
            .set_connector(opening.tls.clone())
            .set_starttls(opening.security == Security::StartTls);
        let (connection, ldap) = LdapConnAsync::with_settings(settings, &target.url)
            .await
            .map_err(|error| problem(error, Step::Connect))?;
        let task = tokio::spawn(connection.drive());
        Ok(Self { ldap, task, operation: opening.operation })
    }

    /// A simple bind as `dn` with `password`: the result code, and the diagnostic text for
    /// [`code::user_bind`] to read and drop.
    pub(crate) async fn bind(
        &mut self,
        dn: &str,
        password: &str,
        step: Step,
    ) -> Result<(u32, String), Problem> {
        let result = self
            .ldap
            .with_timeout(self.operation)
            .simple_bind(dn, password)
            .await
            .map_err(|error| problem(error, step))?;
        Ok((result.rc, result.text))
    }

    /// A search of `base` and everything below it for `filter`, asking for `attributes`: at most
    /// two entries are read, referrals are passed over and never followed.
    pub(crate) async fn search(
        &mut self,
        base: &str,
        filter: &str,
        attributes: &[&str],
    ) -> Result<Found, Problem> {
        self.search_in(Scope::Subtree, (base, filter), attributes).await
    }

    /// As [`Connection::search`], with what the account bound as `dn` may read of each attribute
    /// asked for (`rights.rs`). A server that does not know the control leaves the rights out.
    pub(crate) async fn search_rights(
        &mut self,
        (base, filter): (&str, &str),
        attributes: &[&str],
        dn: &str,
    ) -> Result<Found, Problem> {
        self.ldap.with_controls(vec![RawControl {
            ctype: GET_EFFECTIVE_RIGHTS.to_owned(),
            crit: false,
            val: Some(format!("dn:{dn}").into_bytes()),
        }]);
        self.search(base, filter, attributes).await
    }

    /// Whether the entry `base` exists, for `check`.
    pub(crate) async fn base_exists(&mut self, base: &str) -> Result<(), Problem> {
        // `1.1` asks for no attribute at all (RFC 4511, 4.5.1.8).
        self.search_in(Scope::Base, (base, "(objectClass=*)"), &["1.1"]).await.map(|_| ())
    }

    async fn search_in(
        &mut self,
        scope: Scope,
        (base, filter): (&str, &str),
        attributes: &[&str],
    ) -> Result<Found, Problem> {
        let options = SearchOptions::new()
            .deref(DerefAliases::Never)
            .sizelimit(MAX_ENTRIES)
            .timelimit(SEARCH_TIME_LIMIT_SECS);
        let mut stream = self
            .ldap
            .with_timeout(self.operation)
            .with_search_options(options)
            .streaming_search(base, scope, filter, attributes.to_vec())
            .await
            .map_err(|error| problem(error, Step::Search))?;
        let (mut first, mut references) = (None, 0_usize);
        loop {
            let Some(item) = stream.next().await.map_err(|error| problem(error, Step::Search))?
            else {
                let result = stream.finish().await;
                return match result.rc {
                    SUCCESS => Ok(first.map_or(Found::Nobody, Found::One)),
                    SIZE_LIMIT_EXCEEDED => Ok(Found::Several),
                    other => Err(code::search(other)),
                };
            };
            if item.is_ref() || item.is_intermediate() {
                references = references.saturating_add(1);
                if references > MAX_REFERENCES {
                    return Err(Problem::NotUnderstood(Step::Search));
                }
                continue;
            }
            let entry = Entry::read(item).ok_or(Problem::NotUnderstood(Step::Search))?;
            if first.replace(entry).is_some() {
                // Two entries are enough: the rest is not read.
                return Ok(Found::Several);
            }
        }
    }
}

/// What an ldap3 error during `step` means.
fn problem(error: LdapError, step: Step) -> Problem {
    match error {
        LdapError::Timeout { .. } => Problem::TimedOut(step),
        LdapError::NativeTLS { source } => Problem::Tls(source.to_string()),
        LdapError::Io { source } if step == Step::Connect => Problem::Unreachable(source.kind()),
        // Only StartTLS's answer comes back as an error result while connecting.
        LdapError::LdapResult { result } if step == Step::Connect => {
            Problem::StartTlsRefused(result.rc)
        }
        LdapError::Io { .. }
        | LdapError::OpSend { .. }
        | LdapError::ResultRecv { .. }
        | LdapError::IdScrubSend { .. }
        | LdapError::EndOfStream => Problem::ConnectionLost(step),
        _ => Problem::NotUnderstood(step),
    }
}
