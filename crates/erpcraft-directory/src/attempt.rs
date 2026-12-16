// SPDX-License-Identifier: AGPL-3.0-only
//! A sign-in or a state read at one server, and the servers tried in turn.
//!
//! The order: a server that is out of reach, slow, busy or unavailable, or whose TLS or base is
//! wrong, is left for the next; an answer about the person's credentials, or a refusal of the
//! service account, is final, since every server of the directory would say the same and each
//! try counts towards a lock-out.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::time::Duration;

use futures_util::FutureExt as _;
use tokio::time::{Instant, timeout_at};

use crate::account::{AccountState, DirectoryAccount, Ended};
use crate::code::{self, BindAnswer, ServiceAnswer};
use crate::connection::{Connection, Found, Opening};
use crate::entry::{Entry, One};
use crate::error::{DirectoryError, Failures, Problem, Refusal, ServerFailure, Step};
use crate::filter::{self, MAIL};
use crate::id;
use crate::server::{Target, target};
use crate::settings::{Access, Credentials, Directory};
use crate::state::Assessment;
use crate::time::UnixTime;

/// The longest email taken from the directory (RFC 5321's limit on a path).
const MAX_EMAIL_LEN: usize = 254;

/// The first part of the DN bound as when a name finds nobody: no directory has such an entry,
/// and the bind takes as long as one with a wrong password.
const DECOY_RDN: &str = "cn=erpcraft-no-such-entry-7c1e5a90";

/// Everything one call needs at each server.
pub(crate) struct Context<'a> {
    pub(crate) directory: &'a Directory,
    pub(crate) access: &'a Access,
    pub(crate) opening: Opening<'a>,
    /// The whole call's time limit.
    pub(crate) total: Duration,
    /// The time the account's state is judged at.
    pub(crate) now: Option<UnixTime>,
}

/// What is asked of each server.
#[derive(Clone, Copy)]
pub(crate) enum Task<'a> {
    /// A sign-in with these credentials.
    SignIn(Credentials<'a>),
    /// The state of the account whose stable id is these bytes.
    State(&'a [u8]),
}

/// What a server answered, by [`Task`].
pub(crate) enum Answer {
    /// The account signed in.
    Account(DirectoryAccount),
    /// The account's state.
    State(AccountState),
}

/// What one server's try came to.
pub(crate) enum Outcome<T> {
    /// The answer.
    Done(T),
    /// The person's credentials were refused: final.
    Refused(Refusal),
    /// Something an administrator must change, which every server would say: final.
    Stop(Problem),
    /// This server failed; the next may answer.
    Next(Problem),
}

/// `task` at each server in turn, until one gives a final answer or the time is up.
pub(crate) async fn across_servers(
    context: &Context<'_>,
    task: Task<'_>,
) -> Result<Answer, DirectoryError> {
    let directory = context.directory;
    if directory.servers.is_empty() {
        return Err(DirectoryError::Misconfigured(everywhere(Problem::NoServers)));
    }
    let deadline = Instant::now().checked_add(context.total);
    let mut failures = Vec::new();
    for server in &directory.servers {
        let failed = |problem| ServerFailure { server: server.clone(), problem };
        let Some(target) = target(server, directory.security) else {
            failures.push(failed(Problem::BadServer));
            continue;
        };
        let guarded = async {
            unwound(attempt(context, &target, task))
                .await
                .unwrap_or(Outcome::Next(Problem::NotUnderstood(Step::Total)))
        };
        let outcome = match deadline {
            Some(deadline) => timeout_at(deadline, guarded)
                .await
                .unwrap_or(Outcome::Next(Problem::TimedOut(Step::Total))),
            None => guarded.await,
        };
        match outcome {
            Outcome::Done(answer) => return Ok(answer),
            Outcome::Refused(refusal) => return Err(DirectoryError::Refused(refusal)),
            Outcome::Stop(problem) => {
                failures.push(failed(problem));
                return Err(DirectoryError::Misconfigured(Failures(failures)));
            }
            Outcome::Next(problem) => {
                let is_out_of_time = problem == Problem::TimedOut(Step::Total);
                failures.push(failed(problem));
                if is_out_of_time {
                    break;
                }
            }
        }
    }
    let failures = Failures(failures);
    Err(if failures.any_unavailable() {
        DirectoryError::Unavailable(failures)
    } else {
        DirectoryError::Misconfigured(failures)
    })
}

/// `task` at one server.
async fn attempt(context: &Context<'_>, target: &Target, task: Task<'_>) -> Outcome<Answer> {
    match task {
        Task::SignIn(credentials) => match sign_in_at(context, target, credentials).await {
            Outcome::Done(account) => Outcome::Done(Answer::Account(account)),
            other => other.without_answer(),
        },
        Task::State(id_bytes) => match state_at(context, target, id_bytes).await {
            Outcome::Done(state) => Outcome::Done(Answer::State(state)),
            other => other.without_answer(),
        },
    }
}

impl<T> Outcome<T> {
    /// The outcome of a try that gave no answer, as an outcome of another type.
    fn without_answer<U>(self) -> Outcome<U> {
        match self {
            Self::Refused(refusal) => Outcome::Refused(refusal),
            Self::Stop(problem) => Outcome::Stop(problem),
            Self::Next(problem) => Outcome::Next(problem),
            // Callers pass only outcomes without an answer; one with an answer is a wrong reply.
            Self::Done(_) => Outcome::Next(Problem::NotUnderstood(Step::Total)),
        }
    }
}

/// `future`'s output, or `None` if it panicked. ldap3 panics on some answers it cannot read (a
/// result whose text is not UTF-8, for one) in the caller's task: a server that sends one must
/// not take the request that asked it down with it.
pub(crate) async fn unwound<F: Future>(future: F) -> Option<F::Output> {
    AssertUnwindSafe(future).catch_unwind().await.ok()
}

/// A problem that is no one server's.
pub(crate) fn everywhere(problem: Problem) -> Failures {
    Failures(vec![ServerFailure { server: "every server".to_owned(), problem }])
}

/// The sign-in at one server: find the person with the service account, bind as them on a
/// connection of their own, then read the entry again by its stable id.
async fn sign_in_at(
    context: &Context<'_>,
    target: &Target,
    credentials: Credentials<'_>,
) -> Outcome<DirectoryAccount> {
    let directory = context.directory;
    let filter = filter::user_filter(directory.kind, credentials.user_name);
    let mut service = match service_connection(context, target).await {
        Ok(service) => service,
        Err(outcome) => return outcome,
    };
    let entry = match search(context, &mut service, &filter).await {
        Ok(Found::One(entry)) => entry,
        Ok(other) => {
            // Nobody, or several: bind anyway, so the answer takes as long as a wrong password.
            decoy_bind(context, target, credentials).await;
            let is_nobody = matches!(other, Found::Nobody);
            let refusal = if is_nobody { Refusal::UnknownName } else { Refusal::Ambiguous };
            return Outcome::Refused(refusal);
        }
        Err(outcome) => return outcome,
    };
    let Some(id) = stable_id(directory, &entry) else {
        return Outcome::Stop(Problem::NoStableId);
    };
    if entry.dn.trim().is_empty() {
        // A bind with an empty DN is anonymous on some servers, whatever the password.
        return Outcome::Stop(Problem::NotUnderstood(Step::Search));
    }
    if let Some(outcome) = user_bind(context, target, (&entry.dn, credentials)).await {
        return outcome;
    }
    let entry = match entry_bound(context, &mut service, (&id, &entry.dn)).await {
        Ok(entry) => entry,
        Err(outcome) => return outcome,
    };
    match Assessment::of(directory.kind, &entry, context.now).after_bind() {
        AccountState::Active => Outcome::Done(DirectoryAccount { id, email: email(&entry) }),
        AccountState::Ended(ended) => Outcome::Refused(refusal_for(ended)),
        AccountState::Missing => Outcome::Refused(Refusal::UnknownName),
    }
}

/// The entry with the stable id `id`, read again once a bind as `dn` was accepted.
///
/// A DN can be given to another entry, the id never can: were the DN moved between the search and
/// the bind, the password would be the new holder's and the id the old one's. So the id counts
/// only while its entry still has the DN that was bound, and the account's state and email are
/// those of this later read.
async fn entry_bound<T>(
    context: &Context<'_>,
    service: &mut Connection,
    (id, dn): (&str, &str),
) -> Result<Entry, Outcome<T>> {
    let kind = context.directory.kind;
    let id_bytes = id::id_bytes(kind, id).ok_or(Outcome::Stop(Problem::NoStableId))?;
    match search(context, service, &filter::id_filter(kind, &id_bytes)).await? {
        Found::One(entry) if entry.dn == dn => Ok(entry),
        _ => Err(Outcome::Refused(Refusal::UnknownName)),
    }
}

/// The state of the account whose id is `id_bytes`, at one server.
async fn state_at(
    context: &Context<'_>,
    target: &Target,
    id_bytes: &[u8],
) -> Outcome<AccountState> {
    let filter = filter::id_filter(context.directory.kind, id_bytes);
    let found = match look_up(context, target, &filter).await {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    let state = match found {
        Found::Nobody => AccountState::Missing,
        Found::One(entry) => {
            Assessment::of(context.directory.kind, &entry, context.now).at_refresh()
        }
        Found::Several => AccountState::Ended(Ended::Unreadable),
    };
    Outcome::Done(state)
}

/// A search below the base with the service account, on a connection of its own.
pub(crate) async fn look_up<T>(
    context: &Context<'_>,
    target: &Target,
    filter: &str,
) -> Result<Found, Outcome<T>> {
    let mut service = service_connection(context, target).await?;
    search(context, &mut service, filter).await
}

/// A search below the base on `service`, a connection bound as the service account.
pub(crate) async fn search<T>(
    context: &Context<'_>,
    service: &mut Connection,
    filter: &str,
) -> Result<Found, Outcome<T>> {
    let attributes = filter::attributes(context.directory.kind);
    service.search(&context.directory.base_dn, filter, &attributes).await.map_err(Outcome::Next)
}

/// A connection to `target` bound as the service account.
pub(crate) async fn service_connection<T>(
    context: &Context<'_>,
    target: &Target,
) -> Result<Connection, Outcome<T>> {
    let mut connection = Connection::open(target, &context.opening).await.map_err(Outcome::Next)?;
    let password = context.access.bind_password.expose();
    let (code, _text) = connection
        .bind(&context.directory.bind_dn, password, Step::ServiceBind)
        .await
        .map_err(Outcome::Next)?;
    match code::service_bind(code) {
        Ok(()) => Ok(connection),
        Err(ServiceAnswer::Refused(problem)) => Err(Outcome::Stop(problem)),
        Err(ServiceAnswer::TryNext(problem)) => Err(Outcome::Next(problem)),
    }
}

/// The person's bind as `dn`, on a connection of its own, never the service account's: `None`
/// when the password was accepted.
async fn user_bind<T>(
    context: &Context<'_>,
    target: &Target,
    (dn, credentials): (&str, Credentials<'_>),
) -> Option<Outcome<T>> {
    let mut connection = match Connection::open(target, &context.opening).await {
        Ok(connection) => connection,
        Err(problem) => return Some(Outcome::Next(problem)),
    };
    let password = credentials.password.expose();
    let (code, text) = match connection.bind(dn, password, Step::UserBind).await {
        Ok(answer) => answer,
        Err(problem) => return Some(Outcome::Next(problem)),
    };
    match code::user_bind(code, &text) {
        BindAnswer::Accepted => None,
        BindAnswer::Refused(refusal) => Some(Outcome::Refused(refusal)),
        BindAnswer::TryNext(problem) => Some(Outcome::Next(problem)),
    }
}

/// A bind as a DN no directory has, with the password typed. Its answer is not wanted: the name
/// found nobody, and the person is refused whatever it says.
async fn decoy_bind(context: &Context<'_>, target: &Target, credentials: Credentials<'_>) {
    let dn = format!("{DECOY_RDN},{}", context.directory.base_dn);
    if let Ok(mut connection) = Connection::open(target, &context.opening).await {
        let answer = connection.bind(&dn, credentials.password.expose(), Step::UserBind).await;
        drop(answer);
    }
}

/// The entry's stable id as text, or `None` if it has none, or several.
pub(crate) fn stable_id(directory: &Directory, entry: &Entry) -> Option<String> {
    match entry.one(filter::id_attribute(directory.kind)) {
        One::Value(value) => id::id_text(directory.kind, value),
        One::Absent | One::Several => None,
    }
}

/// The entry's email: its one `mail` value, if it is usable; none with none or several.
pub(crate) fn email(entry: &Entry) -> Option<String> {
    let One::Value(value) = entry.one(MAIL) else {
        return None;
    };
    let text = std::str::from_utf8(value).ok()?.trim();
    let usable = !text.is_empty()
        && text.len() <= MAX_EMAIL_LEN
        && text.contains('@')
        && !text.chars().any(|character| character.is_control() || character.is_whitespace());
    usable.then(|| text.to_owned())
}

fn refusal_for(ended: Ended) -> Refusal {
    match ended {
        Ended::Disabled => Refusal::Disabled,
        Ended::Expired => Refusal::Expired,
        Ended::Locked => Refusal::Locked,
        Ended::Unreadable => Refusal::StateUnreadable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_email_is_the_one_usable_mail() {
        let mail = |values: &[&[u8]]| {
            let attributes: Vec<(&str, &[u8])> =
                values.iter().map(|value| (MAIL, *value)).collect();
            email(&Entry::of("uid=ana", &attributes))
        };
        assert_eq!(mail(&[b" ana@example.com "]).as_deref(), Some("ana@example.com"));
        assert_eq!(mail(&[]), None);
        assert_eq!(mail(&[b"ana@example.com", b"ana@contoso.com"]), None);
        for unusable in [&b""[..], b"ana", b"a na@example.com", b"ana@example.com\n\x07", b"\xff@x"]
        {
            assert_eq!(mail(&[unusable]), None, "{unusable:?}");
        }
    }
}
