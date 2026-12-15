// SPDX-License-Identifier: AGPL-3.0-only
//! Running an `agent-key` command and writing its result lines. A new key is written once, on a
//! line of its own on standard output, so it can be copied or read by a script; no other line,
//! and no error, holds any of it.

use erpcraft_auth::StoredAgentKey;
use erpcraft_auth::clock::Timestamp;

use super::store::{MadeAgentKey, RevokedKey, create_agent_key, list_agent_keys, revoke_agent_key};
use crate::cli::{AgentKeyCommand, AgentKeyRef, NewAgentKeyRequest};
use crate::error::AdminError;
use crate::exit::Exit;
use crate::operator::Admin;
use crate::output::Output;

/// How a time is shown: ISO 8601, UTC, whole seconds.
const ISO_8601_UTC: &str = "%Y-%m-%dT%H:%M:%SZ";

/// The line after a new key.
const SHOWN_ONCE: &str = "Keep the key above now: it will not be shown again.";

/// Runs `command` and writes its result to `output`.
///
/// # Errors
/// As the command's own function, or [`AdminError::Output`].
pub(crate) async fn run(
    admin: &Admin,
    command: &AgentKeyCommand,
    output: &mut Output<'_>,
) -> Result<Exit, AdminError> {
    match command {
        AgentKeyCommand::Create(request) => {
            let made = create_agent_key(admin, request).await?;
            output.line(&created_line(request, &made)).map_err(AdminError::Output)?;
            output.line(made.key.expose()).map_err(AdminError::Output)?;
            output.line(SHOWN_ONCE).map_err(AdminError::Output)?;
        }
        AgentKeyCommand::List { tenant } => {
            for key in list_agent_keys(admin, tenant).await? {
                output.line(&listed_line(&key)?).map_err(AdminError::Output)?;
            }
        }
        AgentKeyCommand::Revoke(named) => {
            let revoked = revoke_agent_key(admin, named).await?;
            output.line(&revoked_line(named, &revoked)).map_err(AdminError::Output)?;
        }
    }
    Ok(Exit::Success)
}

/// The line before a new key: what it is, and whether it may write.
fn created_line(request: &NewAgentKeyRequest, made: &MadeAgentKey) -> String {
    let (id, user, email) = (made.id, made.user.id, &made.user.email);
    let tenant = &request.user.tenant;
    let access = if request.may_write {
        "it may read and change what the user may"
    } else {
        "it may only read what the user may, and change nothing"
    };
    format!("created agent key {id} for user {user} {email} in tenant {tenant}; {access}")
}

/// One line of `agent-key list`: id, email, access, made, state, label, tab-separated. The label
/// comes last, since it is the one free text.
fn listed_line(key: &StoredAgentKey) -> Result<String, AdminError> {
    let access = if key.may_write { "may-write" } else { "read-only" };
    let made = iso_8601(key.created)?;
    let state = match key.revoked {
        Some(at) => format!("revoked {}", iso_8601(at)?),
        None => "active".to_owned(),
    };
    Ok(format!("{}\t{}\t{access}\t{made}\t{state}\t{}", key.id.0, key.email, key.label))
}

/// The line `agent-key revoke` ends with.
fn revoked_line(named: &AgentKeyRef, revoked: &RevokedKey) -> String {
    let (id, label, tenant) = (named.id, &revoked.label, &named.tenant);
    if revoked.changed {
        format!("revoked agent key {id} {label:?} in tenant {tenant}; it is refused from now on")
    } else {
        format!("agent key {id} {label:?} in tenant {tenant} is revoked already; nothing changed")
    }
}

/// `time` in UTC to the second, the fraction cut off.
fn iso_8601(time: Timestamp) -> Result<String, AdminError> {
    let instant = jiff::Timestamp::from_microsecond(time.unix_micros())
        .map_err(AdminError::TimeOutOfRange)?;
    Ok(instant.strftime(ISO_8601_UTC).to_string())
}

#[cfg(test)]
mod tests {
    use erpcraft_auth::{AgentKeyId, UserId};

    use super::*;

    /// 2026-01-15T09:30:00Z (the derivation is in erpcraft-server's `auth/time.rs`).
    const MADE: Timestamp = Timestamp::from_unix_micros(1_768_469_400_000_000);

    fn key() -> StoredAgentKey {
        StoredAgentKey {
            id: AgentKeyId(3),
            user: UserId(7),
            email: "ana@example.com".to_owned(),
            label: "Ana's assistant".to_owned(),
            may_write: false,
            created: MADE,
            revoked: None,
        }
    }

    #[test]
    fn a_listed_key_says_whose_it_is_what_it_may_do_and_whether_it_works() {
        assert_eq!(
            listed_line(&key()).unwrap(),
            "3\tana@example.com\tread-only\t2026-01-15T09:30:00Z\tactive\tAna's assistant"
        );
        // Half an hour and half a second later; the fraction is cut off.
        let revoked = Some(Timestamp::from_unix_micros(1_768_471_200_500_000));
        assert_eq!(
            listed_line(&StoredAgentKey { may_write: true, revoked, ..key() }).unwrap(),
            "3\tana@example.com\tmay-write\t2026-01-15T09:30:00Z\trevoked 2026-01-15T10:00:00Z\t\
             Ana's assistant"
        );
    }

    #[test]
    fn a_revocation_says_what_it_did_or_that_nothing_changed() {
        let named = AgentKeyRef { tenant: "Acme".to_owned(), id: 3 };
        let done = RevokedKey { label: "Assistant".to_owned(), changed: true };
        assert_eq!(
            revoked_line(&named, &done),
            "revoked agent key 3 \"Assistant\" in tenant Acme; it is refused from now on"
        );
        assert_eq!(
            revoked_line(&named, &RevokedKey { changed: false, ..done }),
            "agent key 3 \"Assistant\" in tenant Acme is revoked already; nothing changed"
        );
    }
}
