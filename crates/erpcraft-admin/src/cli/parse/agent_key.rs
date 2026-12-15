// SPDX-License-Identifier: AGPL-3.0-only
//! Reading `agent-key create`, `agent-key list` and `agent-key revoke`.

use super::{EMAIL, Kind, Spec, TENANT, UsageError, is_help, read_flags};
use crate::cli::command::{AgentKeyCommand, AgentKeyRef, Command, NewAgentKeyRequest, UserRef};

/// The command's first word, as errors name it.
const AGENT_KEY: &str = "agent-key";
/// `agent-key create`'s option and switch.
const LABEL: &str = "--label";
const ALLOW_WRITES: &str = "--allow-writes";
/// `agent-key revoke`'s option.
const ID: &str = "--id";
/// What an error lists as the subcommands.
const SUBCOMMANDS: &str = "create, list, revoke";

/// Reads what follows `agent-key`.
///
/// # Errors
/// [`UsageError`] saying what could not be read.
pub(super) fn parse(rest: &[String]) -> Result<Command, UsageError> {
    let (sub, options) = rest.split_first().ok_or(UsageError::MissingSubcommand(AGENT_KEY))?;
    match sub.as_str() {
        word if is_help(word) => Ok(Command::Help),
        "create" => parse_create(options),
        "list" => parse_list(options),
        "revoke" => parse_revoke(options),
        _ => Err(UsageError::UnknownSubcommand { command: AGENT_KEY, takes: SUBCOMMANDS }),
    }
}

fn parse_create(options: &[String]) -> Result<Command, UsageError> {
    let command = "agent-key create";
    let specs = [
        Spec { name: TENANT, kind: Kind::Single },
        Spec { name: EMAIL, kind: Kind::Single },
        Spec { name: LABEL, kind: Kind::Single },
        Spec { name: ALLOW_WRITES, kind: Kind::Switch },
    ];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let user = UserRef {
        tenant: flags.required(command, TENANT)?,
        email: flags.required(command, EMAIL)?,
    };
    let label = flags.required(command, LABEL)?;
    let may_write = flags.switch(ALLOW_WRITES);
    let request = NewAgentKeyRequest { user, label, may_write };
    Ok(Command::AgentKey(AgentKeyCommand::Create(request)))
}

fn parse_list(options: &[String]) -> Result<Command, UsageError> {
    let command = "agent-key list";
    let mut flags = read_flags(command, options, &[Spec { name: TENANT, kind: Kind::Single }])?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    Ok(Command::AgentKey(AgentKeyCommand::List { tenant }))
}

fn parse_revoke(options: &[String]) -> Result<Command, UsageError> {
    let command = "agent-key revoke";
    let specs = [Spec { name: TENANT, kind: Kind::Single }, Spec { name: ID, kind: Kind::Single }];
    let mut flags = read_flags(command, options, &specs)?;
    if flags.help {
        return Ok(Command::Help);
    }
    let tenant = flags.required(command, TENANT)?;
    let id = key_id(&flags.required(command, ID)?)?;
    Ok(Command::AgentKey(AgentKeyCommand::Revoke(AgentKeyRef { tenant, id })))
}

/// `typed` as a key's id.
fn key_id(typed: &str) -> Result<i64, UsageError> {
    typed.parse::<i64>().ok().filter(|id| *id > 0).ok_or(UsageError::NotAnId(ID))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn read(words: &[&str]) -> Result<Command, UsageError> {
        crate::cli::parse(words.iter().map(OsString::from).collect())
    }

    /// `agent-key create` for one user and label, `may_write` or not.
    fn create(may_write: bool) -> Command {
        let user = UserRef { tenant: "Acme".to_owned(), email: "ana@example.com".to_owned() };
        let request = NewAgentKeyRequest { user, label: "Assistant".to_owned(), may_write };
        Command::AgentKey(AgentKeyCommand::Create(request))
    }

    const CREATE: [&str; 8] = [
        "agent-key",
        "create",
        "--tenant",
        "Acme",
        "--email=ana@example.com",
        "--label",
        "Assistant",
        "--allow-writes",
    ];

    #[test]
    fn a_new_key_may_only_read_unless_writes_are_allowed() {
        assert_eq!(read(&CREATE[..7]), Ok(create(false)));
        assert_eq!(read(&CREATE), Ok(create(true)));
    }

    #[test]
    fn allowing_writes_takes_no_value() {
        let words = [&CREATE[..7], &["--allow-writes=no"][..]].concat();
        assert_eq!(read(&words), Err(UsageError::SwitchWithValue("--allow-writes")));
    }

    #[test]
    fn the_keys_of_a_tenant_are_listed() {
        let list = AgentKeyCommand::List { tenant: "Acme".to_owned() };
        assert_eq!(read(&["agent-key", "list", "--tenant", "Acme"]), Ok(Command::AgentKey(list)));
    }

    #[test]
    fn a_key_is_revoked_by_its_id() {
        let key = AgentKeyRef { tenant: "Acme".to_owned(), id: 12 };
        let words = ["agent-key", "revoke", "--tenant", "Acme", "--id", "12"];
        assert_eq!(read(&words), Ok(Command::AgentKey(AgentKeyCommand::Revoke(key))));
    }

    #[test]
    fn an_id_that_is_not_one_is_refused_without_repeating_it() {
        for typed in ["", "0", "-3", "1.5", "9223372036854775808", "kag_secret"] {
            let option = format!("--id={typed}");
            let error = read(&["agent-key", "revoke", "--tenant", "Acme", &option]).unwrap_err();
            assert_eq!(error, UsageError::NotAnId("--id"), "{typed:?}");
            assert_eq!(error.to_string(), "--id takes an id: a whole number above 0");
        }
    }

    #[test]
    fn a_required_option_left_out_is_named() {
        for (words, command, option) in [
            (&CREATE[..4], "agent-key create", "--email"),
            (&CREATE[..5], "agent-key create", "--label"),
            (&["agent-key", "list"][..], "agent-key list", "--tenant"),
            (&["agent-key", "revoke", "--tenant", "Acme"][..], "agent-key revoke", "--id"),
        ] {
            assert_eq!(read(words), Err(UsageError::MissingOption { command, option }));
        }
    }

    #[test]
    fn a_missing_or_unknown_subcommand_is_refused_and_help_is_given() {
        assert_eq!(read(&["agent-key"]), Err(UsageError::MissingSubcommand("agent-key")));
        let unknown =
            UsageError::UnknownSubcommand { command: "agent-key", takes: "create, list, revoke" };
        assert_eq!(read(&["agent-key", "delete"]), Err(unknown));
        for words in [
            &["agent-key", "--help"][..],
            &["agent-key", "create", "-h"],
            &["agent-key", "list", "--help"],
            &["agent-key", "revoke", "--id", "1", "-h"],
        ] {
            assert_eq!(read(words), Ok(Command::Help), "{words:?}");
        }
    }
}
