// SPDX-License-Identifier: AGPL-3.0-only
//! [`AgentRefusal`]: what only an agent can be refused, at `/mcp` (`crate::mcp`), and what it is
//! told. Everything else an agent is refused comes from the routes its tools call, in their own
//! words.

use erpcraft_api::{ApiError, ErrorCode};
use erpcraft_auth::AuthError;
use thiserror::Error;

/// Why an agent was refused before any record route was asked. The `Display` texts are for the
/// log only.
#[derive(Debug, Error)]
pub(crate) enum AgentRefusal {
    /// No agent key, no tenant, or ones that are not known; the sign-in service's reason, when
    /// it was asked, goes to the log only. An access token and an API key are refused here too.
    #[error("no valid agent key")]
    KeyRequired(#[source] Option<AuthError>),
    /// A write with a key that may only read.
    #[error("the agent key may only read")]
    ReadOnlyKey,
    /// The record type has no route for what the tool does.
    #[error("the record type does not offer this operation")]
    NotServed,
}

impl AgentRefusal {
    /// What the agent sees.
    pub(super) fn shown(&self) -> ApiError {
        match self {
            Self::KeyRequired(_) => ApiError::new(ErrorCode::Unauthenticated, KEY_REQUIRED_MESSAGE),
            Self::ReadOnlyKey => ApiError::new(ErrorCode::Forbidden, READ_ONLY_MESSAGE),
            Self::NotServed => ApiError::new(ErrorCode::MethodNotAllowed, NOT_SERVED_MESSAGE),
        }
    }
}

/// The text of every refused credential at `/mcp`, whatever was wrong with it.
const KEY_REQUIRED_MESSAGE: &str = "Agents sign in with an agent key: send a valid one as a \
     bearer token, and the tenant. Access tokens and API keys are not accepted here.";

/// The text of a write with a key that may only read.
const READ_ONLY_MESSAGE: &str = "This agent key may only read, so nothing was changed. Ask an \
     administrator for a key that may write.";

/// The text of an operation the record type has no route for.
const NOT_SERVED_MESSAGE: &str = "This record type does not offer this to agents. Users are \
     created by a person, and a single record type can only be read and replaced.";

#[cfg(test)]
mod tests {
    use erpcraft_auth::TokenRefusal;

    use super::*;

    #[test]
    fn each_refusal_has_its_code_and_status() {
        for (refusal, code, status) in [
            (AgentRefusal::KeyRequired(None), ErrorCode::Unauthenticated, 401),
            (AgentRefusal::ReadOnlyKey, ErrorCode::Forbidden, 403),
            (AgentRefusal::NotServed, ErrorCode::MethodNotAllowed, 405),
        ] {
            let shown = refusal.shown();
            assert_eq!((shown.code, shown.code.status()), (code, status), "{refusal:?}");
        }
    }

    #[test]
    fn every_refused_key_reads_the_same() {
        let revoked = AuthError::TokenRefused(TokenRefusal::Unknown);
        let known = AgentRefusal::KeyRequired(Some(revoked)).shown();
        assert_eq!(known, AgentRefusal::KeyRequired(None).shown());
    }

    #[test]
    fn a_read_only_key_is_told_it_may_only_read() {
        assert!(AgentRefusal::ReadOnlyKey.shown().message.contains("may only read"));
    }
}
