// SPDX-License-Identifier: AGPL-3.0-only
//! The lines `sign-in-directory check` writes: for each server how far it got and what to change,
//! then what the directory says of the person asked about. The entry's email is never printed:
//! only the tenant user's, when one has it, as the other commands show users.

use erpcraft_directory::{Problem, Step, UserCheck, UserLookup};

use super::directory::{DirectoryCheck, TenantUser};

/// Every line of the report, the verdict last.
pub(crate) fn check_lines(check: &DirectoryCheck) -> Vec<String> {
    let mut lines: Vec<String> = check
        .report
        .servers
        .iter()
        .map(|server| match &server.problem {
            None => format!(
                "server {}: reached, certificate trusted, service account signed in, base DN \
                 found",
                server.server
            ),
            Some(problem) => format!("server {}: {}", server.server, advice(problem)),
        })
        .collect();
    if let Some(user) = &check.report.user {
        lines.extend(user_lines(user, check.tenant_user.as_ref()));
    }
    lines.push(verdict(check));
    lines
}

/// What went wrong at a server, and what to change.
fn advice(problem: &Problem) -> String {
    match problem {
        Problem::NoServers => "no server is set; give one or more with --server".to_owned(),
        Problem::BadServer => "not written as host or host:port; set the directory again with a \
                               server such as dc1.example.com or dc1.example.com:636"
            .to_owned(),
        Problem::BadCertificates(why) => format!(
            "the CA certificates in the file named by --ca-name could not be read ({why}); put \
             the CA's certificate there as PEM (Base-64 encoded X.509)"
        ),
        Problem::Unreachable(kind) => format!(
            "not reached ({kind:?}); check the host name, the port (636 for LDAPS, 389 for \
             StartTLS) and any firewall between this machine and the server"
        ),
        Problem::TimedOut(Step::Connect) => "no answer in time while connecting; check the port \
                                              and any firewall that drops the packets"
            .to_owned(),
        Problem::TimedOut(step) => {
            format!("reached, but no answer in time while {step}; the server may be overloaded")
        }
        Problem::Tls(why) => format!(
            "reached, but the TLS handshake failed ({why}): give the CA certificate that issued \
             the server's certificate with --ca-name, and name the server as its certificate \
             does, not by address; if the port does not speak LDAPS, use --start-tls on 389"
        ),
        Problem::StartTlsRefused(code) => format!(
            "reached, but StartTLS was refused (result code {code}): the server has no \
             certificate for it; give it one, or use LDAPS on 636 without --start-tls"
        ),
        Problem::ConnectionLost(step) => format!(
            "the connection was lost while {step}: if this port speaks LDAPS, leave out \
             --start-tls; if it speaks plain LDAP, add --start-tls"
        ),
        Problem::Busy(step) | Problem::Unavailable(step) => format!(
            "reached, but the server said it is busy or unavailable while {step}; try again \
             later, or look at the server"
        ),
        Problem::ServiceRefused(code) => format!(
            "reached and its certificate trusted, but the service account was refused (result \
             code {code}): check --bind-dn and the password in the file named by --secret-name, \
             and that the account is enabled and not locked or expired"
        ),
        Problem::BaseMissing => "reached, certificate trusted, service account signed in, but \
                                 the base DN was not found: check --base-dn"
            .to_owned(),
        Problem::Referral(step) => format!(
            "answered with a referral while {step}: the base DN is held by another server or \
             domain; set --base-dn to one this server holds"
        ),
        Problem::NoStableId => "an entry has no stable id the service account may read".to_owned(),
        Problem::Unexpected { step, code } => {
            format!("answered with result code {code} while {step}; the server's log says why")
        }
        Problem::NotUnderstood(step) => format!(
            "sent an answer that could not be read while {step}; is this an LDAP server, on the \
             right port?"
        ),
    }
}

/// What the directory says of the person, and whether the tenant has a user for them.
fn user_lines(user: &UserCheck, tenant_user: Option<&TenantUser>) -> Vec<String> {
    match user {
        UserCheck::NoServer => vec!["user: not looked up, since no server worked".to_owned()],
        UserCheck::Failed(problem) => vec![format!("user: the search failed: {}", advice(problem))],
        UserCheck::Found(lookup) => found_lines(lookup, tenant_user),
    }
}

fn found_lines(lookup: &UserLookup, tenant_user: Option<&TenantUser>) -> Vec<String> {
    match lookup.entries {
        0 => {
            return vec![
                "user: no entry below the base DN has this user name (Active Directory: \
                 sAMAccountName or userPrincipalName; the others: uid), or the service account \
                 may not see it"
                    .to_owned(),
            ];
        }
        1 => {}
        _ => {
            return vec![
                "user: several entries have this user name, so none of them can sign in".to_owned(),
            ];
        }
    }
    let stable_id = if lookup.has_stable_id {
        "user: entry found, with a stable id"
    } else {
        "user: entry found, but without a stable id the service account may read (objectGUID, \
         entryUUID, ipaUniqueID or nsUniqueId): let it read that attribute"
    };
    vec![
        stable_id.to_owned(),
        email_line(lookup, tenant_user),
        state_line("disabled", lookup.disabled),
        state_line("expired", lookup.expired),
        state_line("locked", lookup.locked),
    ]
}

fn email_line(lookup: &UserLookup, tenant_user: Option<&TenantUser>) -> String {
    match (lookup.mails, lookup.email.is_some(), tenant_user) {
        (0, _, _) => "email: the entry has no mail, so it goes with no user of the tenant; give \
                      it one"
            .to_owned(),
        (1, false, _) => "email: the entry's mail is not a usable address".to_owned(),
        (1, true, None) => "email: one, but no user of the tenant has it; create the user with \
                            that email, or correct the entry's mail"
            .to_owned(),
        (1, true, Some(user)) if user.is_enabled => {
            format!("email: one; user {} {} of the tenant has it", user.id, user.email)
        }
        (1, true, Some(user)) => format!(
            "email: one; user {} {} of the tenant has it, but is disabled",
            user.id, user.email
        ),
        _ => {
            "email: the entry has several mail values, so it goes with no user; keep one".to_owned()
        }
    }
}

fn state_line(what: &str, answer: Option<bool>) -> String {
    match answer {
        Some(false) => format!("{what}: no"),
        Some(true) => format!("{what}: yes"),
        None => format!(
            "{what}: could not be read, which counts as yes; let the service account read the \
             attribute"
        ),
    }
}

fn verdict(check: &DirectoryCheck) -> String {
    if check.can_sign_in() {
        "sign-in through this directory can work".to_owned()
    } else {
        "sign-in through this directory cannot work as it is; see the lines above".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use erpcraft_directory::{CheckReport, ServerCheck};

    use super::*;

    fn server(problem: Option<Problem>) -> ServerCheck {
        ServerCheck { server: "dc1.example.com".to_owned(), problem }
    }

    fn lookup() -> UserLookup {
        UserLookup {
            entries: 1,
            has_stable_id: true,
            mails: 1,
            email: Some("ana@example.com".to_owned()),
            disabled: Some(false),
            expired: Some(false),
            locked: Some(false),
        }
    }

    fn ana(is_enabled: bool) -> TenantUser {
        TenantUser { id: 7, email: "ana@example.com".to_owned(), is_enabled }
    }

    fn check(user: Option<UserCheck>, tenant_user: Option<TenantUser>) -> DirectoryCheck {
        let report = CheckReport { servers: vec![server(None)], user };
        DirectoryCheck { report, tenant_user }
    }

    #[test]
    fn a_working_server_says_how_far_it_got_and_sign_in_can_work() {
        let lines = check_lines(&check(None, None));
        assert_eq!(
            lines,
            [
                "server dc1.example.com: reached, certificate trusted, service account signed \
                 in, base DN found",
                "sign-in through this directory can work",
            ]
        );
    }

    #[test]
    fn every_problem_says_what_to_change() {
        let problems = [
            (Problem::NoServers, "--server"),
            (Problem::BadServer, "host:port"),
            (Problem::BadCertificates("no PEM".to_owned()), "--ca-name"),
            (Problem::Unreachable(io::ErrorKind::ConnectionRefused), "firewall"),
            (Problem::TimedOut(Step::Connect), "firewall"),
            (Problem::TimedOut(Step::Search), "overloaded"),
            (Problem::Tls("untrusted".to_owned()), "--ca-name"),
            (Problem::StartTlsRefused(2), "without --start-tls"),
            (Problem::ConnectionLost(Step::Connect), "--start-tls"),
            (Problem::Busy(Step::Search), "try again"),
            (Problem::ServiceRefused(49), "--secret-name"),
            (Problem::BaseMissing, "--base-dn"),
            (Problem::Referral(Step::Search), "--base-dn"),
            (Problem::Unexpected { step: Step::Search, code: 80 }, "result code 80"),
            (Problem::NotUnderstood(Step::ServiceBind), "LDAP server"),
        ];
        for (problem, says) in problems {
            let checked = DirectoryCheck {
                report: CheckReport { servers: vec![server(Some(problem.clone()))], user: None },
                tenant_user: None,
            };
            let lines = check_lines(&checked);
            assert!(lines[0].contains(says), "{problem:?}: {}", lines[0]);
            assert!(!checked.can_sign_in(), "{problem:?}");
            assert!(lines[1].contains("cannot work"), "{problem:?}");
        }
    }

    #[test]
    fn a_person_with_an_enabled_tenant_user_can_sign_in() {
        let checked = check(Some(UserCheck::Found(lookup())), Some(ana(true)));
        let lines = check_lines(&checked);
        assert_eq!(
            &lines[1..],
            [
                "user: entry found, with a stable id",
                "email: one; user 7 ana@example.com of the tenant has it",
                "disabled: no",
                "expired: no",
                "locked: no",
                "sign-in through this directory can work",
            ]
        );
    }

    #[test]
    fn a_person_without_a_tenant_user_or_with_a_disabled_one_cannot() {
        let no_user = check(Some(UserCheck::Found(lookup())), None);
        assert!(!no_user.can_sign_in());
        let lines = check_lines(&no_user);
        assert!(lines[2].contains("no user of the tenant has it"), "{lines:?}");
        assert!(!lines.join("\n").contains("ana@example.com"), "the entry's email is printed");
        let disabled = check(Some(UserCheck::Found(lookup())), Some(ana(false)));
        assert!(!disabled.can_sign_in());
        assert!(check_lines(&disabled)[2].ends_with("but is disabled"));
    }

    #[test]
    fn a_closed_or_unreadable_or_unidentifiable_entry_cannot_sign_in() {
        let entries = [
            UserLookup { locked: Some(true), ..lookup() },
            UserLookup { disabled: None, ..lookup() },
            UserLookup { has_stable_id: false, ..lookup() },
            UserLookup { entries: 0, ..lookup() },
            UserLookup { entries: 2, ..lookup() },
        ];
        for entry in entries {
            let checked = check(Some(UserCheck::Found(entry.clone())), Some(ana(true)));
            assert!(!checked.can_sign_in(), "{entry:?}");
        }
        let unread = check_lines(&check(
            Some(UserCheck::Found(UserLookup { disabled: None, ..lookup() })),
            Some(ana(true)),
        ));
        assert!(unread[3].starts_with("disabled: could not be read"), "{unread:?}");
    }

    #[test]
    fn mails_none_several_or_unusable_are_told_apart() {
        let lines = |entry: UserLookup| check_lines(&check(Some(UserCheck::Found(entry)), None));
        let none = lines(UserLookup { mails: 0, email: None, ..lookup() });
        assert!(none[2].contains("no mail"), "{none:?}");
        let several = lines(UserLookup { mails: 2, email: None, ..lookup() });
        assert!(several[2].contains("several mail values"), "{several:?}");
        let unusable = lines(UserLookup { email: None, ..lookup() });
        assert!(unusable[2].contains("not a usable address"), "{unusable:?}");
    }

    #[test]
    fn no_server_or_a_failed_search_leaves_the_person_unknown() {
        let no_server = check(Some(UserCheck::NoServer), None);
        assert_eq!(check_lines(&no_server)[1], "user: not looked up, since no server worked");
        let failed = check(Some(UserCheck::Failed(Problem::BaseMissing)), None);
        assert!(check_lines(&failed)[1].starts_with("user: the search failed"));
        assert!(!failed.can_sign_in());
    }
}
