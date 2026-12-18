// SPDX-License-Identifier: AGPL-3.0-only
//! Running a command about how a tenant's users sign in, and writing its result lines.

use erpcraft_auth::{
    LocalAdministrator, ProviderChange, ProviderKind, ProviderSet, SignInProviderSettings,
};

use super::check_lines::check_lines;
use super::directory::{check_directory, set_directory};
use super::link::{OpenedLinks, open_links, remove_link};
use super::local_admin::{add_local_admin, list_local_admins, remove_local_admin};
use super::provider::{remove_provider, set_password_sign_in, set_provider, show_provider};
use super::two_factor_rule::{
    required_line, rule_line, set_two_factor_rule, show_two_factor_rule,
};
use crate::cli::{OpenLinkRequest, SignInCommand, UserRef};
use crate::error::AdminError;
use crate::exit::Exit;
use crate::operator::Admin;
use crate::output::Output;
use crate::time::iso_8601;
use crate::user::Switched;

/// Runs `command` and writes its result to `output`. `sign-in-directory check` exits with
/// [`Exit::Failure`] after its lines when sign-in could not work.
///
/// # Errors
/// As the command's own function, or [`AdminError::Output`].
pub(crate) async fn run(
    admin: &Admin,
    command: &SignInCommand,
    output: &mut Output<'_>,
) -> Result<Exit, AdminError> {
    let (lines, exit) = match command {
        SignInCommand::CheckDirectory(request) => {
            let check = check_directory(admin, request).await?;
            let exit = if check.can_sign_in() { Exit::Success } else { Exit::Failure };
            (check_lines(&check), exit)
        }
        command => (lines(admin, command).await?, Exit::Success),
    };
    for line in lines {
        output.line(&line).map_err(AdminError::Output)?;
    }
    Ok(exit)
}

/// Runs `command` and gives its result lines.
async fn lines(admin: &Admin, command: &SignInCommand) -> Result<Vec<String>, AdminError> {
    Ok(match command {
        SignInCommand::SetProvider(request) => {
            vec![set_line(&request.tenant, &set_provider(admin, request).await?)]
        }
        SignInCommand::SetDirectory(request) => {
            vec![set_line(&request.tenant, &set_directory(admin, request).await?)]
        }
        // `run` writes the check's lines itself, for its exit code.
        SignInCommand::CheckDirectory(_) => Vec::new(),
        SignInCommand::ShowProvider { tenant } => {
            let mut lines = shown_lines(tenant, show_provider(admin, tenant).await?.as_ref());
            lines.push(rule_line(show_two_factor_rule(admin, tenant).await?));
            lines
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
        SignInCommand::RequireTwoFactor { tenant, rule } => {
            let is_changed = set_two_factor_rule(admin, (tenant, *rule)).await?;
            vec![required_line(tenant, (*rule, is_changed))]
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

/// `sign-in-provider show`: one setting a line, its name, a tab and its value; each kind's own
/// settings, and never a secret, only the names it is found by.
fn shown_lines(tenant: &str, settings: Option<&SignInProviderSettings>) -> Vec<String> {
    let Some(settings) = settings else {
        return vec![format!("tenant {tenant} has no sign-in provider")];
    };
    let passwords = if settings.password_sign_in { "on" } else { "off" };
    let mut lines = match &settings.kind {
        ProviderKind::OpenIdConnect { client_id, subject_claim } => vec![
            "kind\topenid-connect".to_owned(),
            format!("issuer\t{}", settings.issuer),
            format!("client-id\t{client_id}"),
            format!("secret-name\t{}", settings.secret_name),
            format!("account-claim\t{}", subject_claim.as_str()),
        ],
        ProviderKind::Directory(directory) => {
            let mut lines = vec![
                "kind\tdirectory".to_owned(),
                format!("directory\t{}", directory.kind.as_str()),
                format!("security\t{}", directory.security.as_str()),
            ];
            lines.extend(directory.servers.iter().map(|server| format!("server\t{server}")));
            lines.extend([
                format!("base-dn\t{}", directory.base_dn),
                format!("bind-dn\t{}", directory.bind_dn),
                format!("secret-name\t{}", settings.secret_name),
                format!("ca-name\t{}", directory.ca_name.as_deref().unwrap_or("none")),
            ]);
            lines
        }
    };
    lines.push(format!("label\t{}", settings.label));
    lines.push(format!("password-sign-in\t{passwords}"));
    lines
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
    Ok(match (&request.email, &request.directory_user) {
        (Some(email), Some(_)) => format!(
            "linking is open for {} in tenant {tenant} until {until}, for the directory account \
             named alone: their next sign-in with it links them",
            email.trim().to_lowercase()
        ),
        (Some(email), None) => format!(
            "linking is open for {} in tenant {tenant} until {until}: their next sign-in through \
             the provider links them",
            email.trim().to_lowercase()
        ),
        (None, _) => format!(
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
    use erpcraft_auth::{
        DirectoryKind, DirectorySecurity, DirectorySettings, SubjectClaim, UserId,
    };

    use super::*;

    fn settings() -> SignInProviderSettings {
        SignInProviderSettings {
            issuer: "https://id.example".to_owned(),
            secret_name: "acme".to_owned(),
            label: "Acme account".to_owned(),
            password_sign_in: false,
            kind: ProviderKind::OpenIdConnect {
                client_id: "erpcraft".to_owned(),
                subject_claim: SubjectClaim::Sub,
            },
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
                "kind\topenid-connect",
                "issuer\thttps://id.example",
                "client-id\terpcraft",
                "secret-name\tacme",
                "account-claim\tsub",
                "label\tAcme account",
                "password-sign-in\toff",
            ]
        );
    }

    #[test]
    fn a_directory_is_shown_with_its_own_settings_and_no_secret() {
        let directory = DirectorySettings {
            kind: DirectoryKind::ActiveDirectory,
            security: DirectorySecurity::Ldaps,
            servers: vec!["dc1.example.com".to_owned(), "dc2.example.com:636".to_owned()],
            base_dn: "DC=example,DC=com".to_owned(),
            bind_dn: "CN=erpcraft-reader,DC=example,DC=com".to_owned(),
            ca_name: None,
        };
        let settings = SignInProviderSettings {
            password_sign_in: true,
            kind: ProviderKind::Directory(directory),
            ..settings()
        };
        assert_eq!(
            shown_lines("Acme", Some(&settings)),
            [
                "kind\tdirectory",
                "directory\tactive-directory",
                "security\tldaps",
                "server\tdc1.example.com",
                "server\tdc2.example.com:636",
                "base-dn\tDC=example,DC=com",
                "bind-dn\tCN=erpcraft-reader,DC=example,DC=com",
                "secret-name\tacme",
                "ca-name\tnone",
                "label\tAcme account",
                "password-sign-in\ton",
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
        let all = OpenLinkRequest {
            tenant: "Acme".to_owned(),
            email: None,
            directory_user: None,
            days: 7,
        };
        let line = opened_line(&all, &opened).unwrap();
        let expected = "linking is open for 2 user(s) with no link in tenant Acme until \
                        2026-01-15T09:30:00Z";
        assert!(line.starts_with(expected), "{line}");
        let one = OpenLinkRequest { email: Some(" Ana@Example.com".to_owned()), ..all };
        let line = opened_line(&one, &opened).unwrap();
        assert!(line.starts_with("linking is open for ana@example.com in tenant Acme"), "{line}");
        let named = OpenLinkRequest { directory_user: Some("ana".to_owned()), ..one };
        let line = opened_line(&named, &opened).unwrap();
        assert!(line.contains("for the directory account named alone"), "{line}");
    }
}
