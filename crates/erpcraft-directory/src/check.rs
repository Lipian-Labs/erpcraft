// SPDX-License-Identifier: AGPL-3.0-only
//! [`CheckReport`]: what `erpcraft-admin sign-in-directory check` says of a directory. Every
//! server is tried, not only until one answers, so an administrator sees each one's problem. Only a
//! refused service account ends the round, as it ends a sign-in: each try counts towards that
//! account's lock-out.

use std::fmt;

use tokio::time::timeout;

use crate::attempt::{Context, Outcome, email, search, service_connection, stable_id, unwound};
use crate::connection::{Connection, Found};
use crate::entry::Entry;
use crate::error::{Problem, Step};
use crate::filter::{self, MAIL};
use crate::rights;
use crate::server::target;
use crate::settings::Directory;
use crate::state::{Assessment, StateAnswer};

/// What was found at each server, and of the person asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    /// Each server, in the order configured.
    pub servers: Vec<ServerCheck>,
    /// The person asked about, when one was.
    pub user: Option<UserCheck>,
}

/// One server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCheck {
    /// The server as configured.
    pub server: String,
    /// The first thing that went wrong there: `None` when it was reached, its certificate was
    /// trusted, the service account signed in and the base was found.
    pub problem: Option<Problem>,
}

/// The person asked about, looked up at the first server that works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserCheck {
    /// No server worked, so nobody was looked up.
    NoServer,
    /// Not looked up: a server refused the service account, and another bind would count towards
    /// its lock-out.
    NotTried,
    /// The search failed.
    Failed(Problem),
    /// What the search found.
    Found(UserLookup),
}

/// What the directory says of the person. The stable id and the email are personal, and `Debug`
/// hides them.
#[derive(Clone, PartialEq, Eq)]
pub struct UserLookup {
    /// How many entries have the name: 0, 1, or 2 for "several".
    pub entries: usize,
    /// The one entry's stable id, when it has a usable one: for the caller to find the account's
    /// link, not to print.
    pub stable_id: Option<String>,
    /// How many `mail` values the one entry has.
    pub mails: usize,
    /// Its email, when it has exactly one that is usable: for the caller to compare with the
    /// tenant's users, not to print.
    pub email: Option<String>,
    /// Whether it is disabled.
    pub disabled: StateAnswer,
    /// Whether it is expired.
    pub expired: StateAnswer,
    /// Whether it is locked.
    pub locked: StateAnswer,
}

impl fmt::Debug for UserLookup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserLookup")
            .field("entries", &self.entries)
            .field("stable_id", &self.stable_id.as_ref().map(|_| "<redacted>"))
            .field("mails", &self.mails)
            .field("email", &self.email.as_ref().map(|_| "<redacted>"))
            .field("disabled", &self.disabled)
            .field("expired", &self.expired)
            .field("locked", &self.locked)
            .finish()
    }
}

impl UserLookup {
    /// `entries` entries, of which nothing else is known.
    fn of_entries(entries: usize) -> Self {
        Self {
            entries,
            stable_id: None,
            mails: 0,
            email: None,
            disabled: StateAnswer::Unreadable,
            expired: StateAnswer::Unreadable,
            locked: StateAnswer::Unreadable,
        }
    }

    /// Whether this person could sign in: one entry, with a stable id, not closed in any way
    /// that could be read, and nothing that could not.
    pub fn can_sign_in(&self) -> bool {
        self.entries == 1
            && self.stable_id.is_some()
            && [self.disabled, self.expired, self.locked].iter().all(|answer| answer.is_open())
    }
}

impl CheckReport {
    /// Whether sign-in could work: some server works, and the person asked about, if any, could
    /// sign in.
    pub fn can_sign_in(&self) -> bool {
        let any_server = self.servers.iter().any(|server| server.problem.is_none());
        let user = match &self.user {
            None => true,
            Some(UserCheck::Found(lookup)) => lookup.can_sign_in(),
            Some(UserCheck::NoServer | UserCheck::NotTried | UserCheck::Failed(_)) => false,
        };
        any_server && user
    }

    /// The report when nothing could be tried at all.
    pub(crate) fn failed_everywhere(directory: &Directory, problem: &Problem) -> Self {
        let servers = directory
            .servers
            .iter()
            .map(|server| ServerCheck { server: server.clone(), problem: Some(problem.clone()) })
            .collect();
        Self { servers, user: None }
    }
}

/// Every server in turn, then the person at the first that works.
pub(crate) async fn run_check(context: &Context<'_>, user_name: Option<&str>) -> CheckReport {
    let mut servers = Vec::new();
    let mut is_refused = false;
    for server in &context.directory.servers {
        if is_refused {
            let problem = Some(Problem::NotTried);
            servers.push(ServerCheck { server: server.clone(), problem });
            continue;
        }
        let checked = async {
            unwound(check_server(context, server))
                .await
                .unwrap_or(Some(Problem::NotUnderstood(Step::Total)))
        };
        let problem =
            timeout(context.total, checked).await.unwrap_or(Some(Problem::TimedOut(Step::Total)));
        is_refused = matches!(problem, Some(Problem::ServiceRefused(_)));
        servers.push(ServerCheck { server: server.clone(), problem });
    }
    let working = servers.iter().find(|server| server.problem.is_none());
    let user = match (user_name, working) {
        (None, _) => None,
        (Some(_), None) => Some(UserCheck::NoServer),
        // The look-up binds once more, at a server that took the account before.
        (Some(_), Some(_)) if is_refused => Some(UserCheck::NotTried),
        (Some(name), Some(server)) => Some(check_user_in_time(context, &server.server, name).await),
    };
    CheckReport { servers, user }
}

/// [`check_user`] within the time a whole sign-in has.
async fn check_user_in_time(context: &Context<'_>, server: &str, name: &str) -> UserCheck {
    let checked = async {
        unwound(check_user(context, server, name))
            .await
            .unwrap_or(UserCheck::Failed(Problem::NotUnderstood(Step::Total)))
    };
    timeout(context.total, checked)
        .await
        .unwrap_or(UserCheck::Failed(Problem::TimedOut(Step::Total)))
}

/// The first problem at `server`, or `None`.
async fn check_server(context: &Context<'_>, server: &str) -> Option<Problem> {
    let Some(target) = target(server, context.directory.security) else {
        return Some(Problem::BadServer);
    };
    let mut connection = match service_connection::<()>(context, &target).await {
        Ok(connection) => connection,
        Err(outcome) => return Some(problem_of(outcome)),
    };
    connection.base_exists(&context.directory.base_dn).await.err()
}

/// What the directory at `server` says of `name`.
async fn check_user(context: &Context<'_>, server: &str, name: &str) -> UserCheck {
    let Some(target) = target(server, context.directory.security) else {
        return UserCheck::Failed(Problem::BadServer);
    };
    let filter = filter::user_filter(context.directory.kind, name);
    let mut service = match service_connection::<()>(context, &target).await {
        Ok(service) => service,
        Err(outcome) => return UserCheck::Failed(problem_of(outcome)),
    };
    let found = match search::<()>(context, &mut service, &filter).await {
        Ok(found) => found,
        Err(outcome) => return UserCheck::Failed(problem_of(outcome)),
    };
    UserCheck::Found(match found {
        Found::Nobody => UserLookup::of_entries(0),
        Found::Several => UserLookup::of_entries(2),
        Found::One(entry) => {
            let assessment = match assess(context, &mut service, (&filter, &entry)).await {
                Ok(assessment) => assessment,
                Err(problem) => return UserCheck::Failed(problem),
            };
            let [disabled, expired, locked] = assessment.answers();
            UserLookup {
                stable_id: stable_id(context.directory, &entry),
                mails: entry.values(MAIL).len(),
                email: email(&entry),
                disabled,
                expired,
                locked,
                ..UserLookup::of_entries(1)
            }
        }
    })
}

/// The state of `entry`, found with `filter`, where a "no" counts only if the service account may
/// read the attribute it rests on, as far as this kind of directory says.
async fn assess(
    context: &Context<'_>,
    service: &mut Connection,
    (filter, entry): (&str, &Entry),
) -> Result<Assessment, Problem> {
    let Directory { kind, base_dn, bind_dn, .. } = context.directory;
    let assessment = Assessment::of(*kind, entry, context.now);
    if !rights::can_be_asked(*kind) {
        return Ok(assessment);
    }
    let attributes = filter::attributes(*kind);
    let found = service.search_rights((base_dn, filter), &attributes, bind_dn).await?;
    Ok(match found {
        Found::One(entry) => {
            assessment.with_hidden(*kind, |attribute| rights::is_hidden(&entry, attribute))
        }
        Found::Nobody | Found::Several => assessment,
    })
}

/// The problem a failed try names.
fn problem_of<T>(outcome: Outcome<T>) -> Problem {
    match outcome {
        Outcome::Stop(problem) | Outcome::Next(problem) => problem,
        // Neither comes from connecting and binding as the service account.
        Outcome::Done(_) | Outcome::Refused(_) => Problem::NotUnderstood(Step::ServiceBind),
    }
}
