// SPDX-License-Identifier: AGPL-3.0-only
//! Running a command about how a tenant's users sign in, and writing its result lines.

use erpcraft_auth::{LocalAdministrator, ProviderChange, ProviderSet, SignInProviderSettings};

use super::link::{OpenedLinks, open_links, remove_link};
use super::local_admin::{add_local_admin, list_local_admins, remove_local_admin};
use super::provider::{remove_provider, set_password_sign_in, set_provider, show_provider};
use crate::cli::{OpenLinkRequest, SignInCommand, UserRef};
use crate::error::AdminError;
use crate::exit::Exit;
use crate::operator::Admin;
use crate::output::Output;
use crate::time::iso_8601;
use crate::user::Switched;

/// Runs `command` and writes its result to `output`.
///
/// # Errors
/// As the command's own function, or [`AdminError::Output`].
pub(crate) async fn run(
    admin: &Admin,
    command: &SignInCommand,
    output: &mut Output<'_>,
) -> Result<Exit, AdminError> {
    for line in lines(admin, command).await? {
        output.line(&line).map_err(AdminError::Output)?;
    }
    Ok(Exit::Success)
}

/// Runs `command` and gives its result lines.
async fn lines(admin: &Admin, command: &SignInCommand) -> Result<Vec<String>, AdminError> {
    Ok(match command {
        SignInCommand::SetProvider(request) => {
            vec![set_line(&request.tenant, &set_provider(admin, request).await?)]
        }
        SignInCommand::ShowProvider { tenant } => {
            shown_lines(tenant, show_provider(admin, tenant).await?.as_ref())
        }
        SignInCommand::RemoveProvider { tenant } => {
            let removed = remove_provider(admin, tenant).await?;
            let (issuer, links) = (&removed.issuer, removed.unlinked.len());
            vec![format!(
                "removed sign-in provider {issuer} from tenant {tenant}, with {links} link(s)"
            )]
        }
        SignInCommand::Passwords { tenant, is_allowed } => {
            let is_changed = set_password_sign_in(admin, (tenant, *is_allowed)).await?;
            vec![passwords_line(tenant, (*is_allowed, is_changed))]
        }
        SignInCommand::AddLocalAdmin(named) => {
            vec![added_line(named, &add_local_admin(admin, named).await?)]
        }
        SignInCommand::RemoveLocalAdmin(named) => {
            vec![taken_off_line(named, &remove_local_admin(admin, named).await?)]
        }
        SignInCommand::ListLocalAdmins { tenant } => {
            list_local_admins(admin, tenant).await?.iter().map(listed_line).collect()
        }
        SignInCommand::OpenLink(request) => {
            vec![opened_line(request, &open_links(admin, request).await?)?]
        }
        SignInCommand::RemoveLink(named) => {
            vec![unlinked_line(named, &remove_link(admin, named).await?)]
        }
    })
}

/// The line `sign-in-provider set` ends with.
fn set_line(tenant: &str, set: &ProviderSet) -> String {
    let (issuer, label) = (&set.settings.issuer, &set.settings.label);
    match (set.change, set.unlinked.len()) {
        (ProviderChange::Set, _) => {
            format!("set sign-in provider {issuer} ({label}) for tenant {tenant}")
        }
        (ProviderChange::Changed, 0) => {
            format!("changed sign-in provider of tenant {tenant}: {issuer} ({label})")
        }
        (ProviderChange::Changed, links) => format!(
            "changed sign-in provider of tenant {tenant}: {issuer} ({label}); {links} link(s) to \
             the old one were removed"
        ),
        (ProviderChange::Unchanged, _) => {
            format!("tenant {tenant} has sign-in provider {issuer} so already; nothing changed")
        }
    }
}

/// `sign-in-provider show`: one setting a line, its name, a tab and its value.
fn shown_lines(tenant: &str, settings: Option<&SignInProviderSettings>) -> Vec<String> {
    let Some(settings) = settings else {
        return vec![format!("tenant {tenant} has no sign-in provider")];
    };
    let passwords = if settings.password_sign_in { "on" } else { "off" };
    vec![
        format!("issuer\t{}", settings.issuer),
        format!("client-id\t{}", settings.client_id),
        format!("secret-name\t{}", settings.secret_name),
        format!("label\t{}", settings.label),
        format!("account-claim\t{}", settings.subject_claim.as_str()),
        format!("password-sign-in\t{passwords}"),
    ]
}

/// The line `password-sign-in` ends with.
fn passwords_line(tenant: &str, (is_allowed, is_changed): (bool, bool)) -> String {
    match (is_allowed, is_changed) {
        (false, true) => format!(
            "password sign-in is off in tenant {tenant}: only its local administrators may use \
             one; the password sessions of everybody else were ended"
        ),
        (true, true) => format!("password sign-in is on in tenant {tenant}"),
        (false, false) => {
            format!("password sign-in is off in tenant {tenant} already; nothing changed")
        }
        (true, false) => {
            format!("password sign-in is on in tenant {tenant} already; nothing changed")
        }
    }
}

/// The line `local-admin add` ends with.
fn added_line(named: &UserRef, switched: &Switched) -> String {
    let (id, email, tenant) = (switched.user.id, &switched.user.email, &named.tenant);
    if switched.changed {
        format!("user {id} {email} is now a local administrator of tenant {tenant}")
    } else {
        format!(
            "user {id} {email} is a local administrator of tenant {tenant} already; nothing \
             changed"
        )
    }
}

/// The line `local-admin remove` ends with.
fn taken_off_line(named: &UserRef, switched: &Switched) -> String {
    let (id, email, tenant) = (switched.user.id, &switched.user.email, &named.tenant);
    if switched.changed {
        format!("user {id} {email} is no longer a local administrator of tenant {tenant}")
    } else {
        format!("user {id} {email} is no local administrator of tenant {tenant}; nothing changed")
    }
}

/// One line of `local-admin list`: id, email, and `ready` or what keeps them from signing in with
/// a password and managing the system.
fn listed_line(listed: &LocalAdministrator) -> String {
    let missing: Vec<&str> = [
        (listed.is_enabled, "disabled"),
        (listed.has_password, "no password"),
        (listed.is_system_manager, "not a System Manager"),
    ]
    .into_iter()
    .filter_map(|(is_met, lack)| (!is_met).then_some(lack))
    .collect();
    let state = if missing.is_empty() { "ready".to_owned() } else { missing.join(", ") };
    format!("{}\t{}\t{state}", listed.user.0, listed.email)
}

/// The line `sign-in-link open` ends with.
fn opened_line(request: &OpenLinkRequest, opened: &OpenedLinks) -> Result<String, AdminError> {
    let (tenant, until) = (&request.tenant, iso_8601(opened.expires_at)?);
    Ok(match &request.email {
        Some(email) => format!(
            "linking is open for {} in tenant {tenant} until {until}: their next sign-in through \
             the provider links them",
            email.trim().to_lowercase()
        ),
        None => format!(
            "linking is open for {} user(s) with no link in tenant {tenant} until {until}: the \
             next sign-in of each through the provider links them",
            opened.users.len()
        ),
    })
}

/// The line `sign-in-link remove` ends with.
fn unlinked_line(named: &UserRef, switched: &Switched) -> String {
    let (id, email, tenant) = (switched.user.id, &switched.user.email, &named.tenant);
    if switched.changed {
        format!(
            "removed the link of user {id} {email} in tenant {tenant}; the sessions they started \
             through the provider were ended"
        )
    } else {
        format!("user {id} {email} in tenant {tenant} has no link; nothing changed")
    }
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::clock::Timestamp;
    use erpcraft_auth::{SubjectClaim, UserId};

    use super::*;

    fn settings() -> SignInProviderSettings {
        SignInProviderSettings {
            issuer: "https://id.example".to_owned(),
            client_id: "erpcraft".to_owned(),
            secret_name: "acme".to_owned(),
            label: "Acme account".to_owned(),
            subject_claim: SubjectClaim::Sub,
            password_sign_in: false,
        }
    }

    #[test]
    fn a_provider_set_changed_or_left_alone_says_so() {
        let line = |change, unlinked| {
            set_line("Acme", &ProviderSet { settings: settings(), change, unlinked })
        };
        assert_eq!(
            line(ProviderChange::Set, Vec::new()),
            "set sign-in provider https://id.example (Acme account) for tenant Acme"
        );
        assert_eq!(
            line(ProviderChange::Changed, vec![UserId(7)]),
            "changed sign-in provider of tenant Acme: https://id.example (Acme account); 1 \
             link(s) to the old one were removed"
        );
        assert_eq!(
            line(ProviderChange::Unchanged, Vec::new()),
            "tenant Acme has sign-in provider https://id.example so already; nothing changed"
        );
    }

    #[test]
    fn a_provider_is_shown_one_setting_a_line() {
        assert_eq!(shown_lines("Acme", None), ["tenant Acme has no sign-in provider"]);
        assert_eq!(
            shown_lines("Acme", Some(&settings())),
            [
                "issuer\thttps://id.example",
                "client-id\terpcraft",
                "secret-name\tacme",
                "label\tAcme account",
                "account-claim\tsub",
                "password-sign-in\toff",
            ]
        );
    }

    #[test]
    fn a_listed_local_administrator_is_ready_or_says_what_is_missing() {
        let ready = LocalAdministrator {
            user: UserId(7),
            email: "ana@example.com".to_owned(),
            is_enabled: true,
            has_password: true,
            is_system_manager: true,
        };
        assert_eq!(listed_line(&ready), "7\tana@example.com\tready");
        let short = LocalAdministrator { has_password: false, is_system_manager: false, ..ready };
        assert_eq!(listed_line(&short), "7\tana@example.com\tno password, not a System Manager");
    }

    #[test]
    fn opened_linking_says_for_whom_and_until_when() {
        // 2026-01-15T09:30:00Z (the derivation is in erpcraft-server's `auth/time.rs`).
        let expires_at = Timestamp::from_unix_micros(1_768_469_400_000_000);
        let opened = OpenedLinks { users: vec![UserId(7), UserId(8)], expires_at };
        let all = OpenLinkRequest { tenant: "Acme".to_owned(), email: None, days: 7 };
        let line = opened_line(&all, &opened).unwrap();
        let expected = "linking is open for 2 user(s) with no link in tenant Acme until \
                        2026-01-15T09:30:00Z";
        assert!(line.starts_with(expected), "{line}");
        let one = OpenLinkRequest { email: Some(" Ana@Example.com".to_owned()), ..all };
        let line = opened_line(&one, &opened).unwrap();
        assert!(line.starts_with("linking is open for ana@example.com in tenant Acme"), "{line}");
    }
}
