// SPDX-License-Identifier: AGPL-3.0-only
//! An agent's idempotency keys, kept apart from everybody else's.
//!
//! The API keeps keys by user, and an agent acts as its user. Were its keys sent on as they are,
//! an agent and a program of the user's own that happened to pick the same key could get each
//! other's stored answers: a success for a write that was never made, when the two requests
//! differ only in the version they expect, which the request hash leaves out. So the key sent on
//! is made from the agent key's id and the agent's own words.

use axum::http::{HeaderMap, HeaderValue};
use erpcraft_api::IDEMPOTENCY_KEY_HEADER;
use erpcraft_auth::AgentKeyId;
use sha2::{Digest, Sha256};

use crate::respond::ServerError;

/// Makes the idempotency key in `headers`, if there is one, `agent`'s own: the same for the same
/// agent key and words, so a retry is still recognised.
///
/// # Errors
/// [`ServerError::Internal`] if the new key is no header value, which its characters rule out.
pub(super) fn keep_apart(headers: &mut HeaderMap, agent: AgentKeyId) -> Result<(), ServerError> {
    let Some(given) = headers.get(IDEMPOTENCY_KEY_HEADER) else {
        return Ok(());
    };
    let words = hex::encode(Sha256::digest(given.as_bytes()));
    let own = HeaderValue::try_from(format!("agent-{}-{words}", agent.0))
        .map_err(|_| ServerError::Internal("an agent's idempotency key could not be made"))?;
    headers.insert(IDEMPOTENCY_KEY_HEADER, own);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edge::is_visible_key;

    /// The key sent on for `words` from agent key `agent`.
    fn sent(agent: i64, words: &str) -> String {
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_KEY_HEADER, HeaderValue::from_str(words).unwrap());
        keep_apart(&mut headers, AgentKeyId(agent)).unwrap();
        headers[IDEMPOTENCY_KEY_HEADER].to_str().unwrap().to_owned()
    }

    #[test]
    fn a_retry_keeps_its_key_and_no_two_agents_share_one() {
        assert_eq!(sent(7, "change-1"), sent(7, "change-1"));
        assert_ne!(sent(7, "change-1"), sent(8, "change-1"));
        assert_ne!(sent(7, "change-1"), sent(7, "change-2"));
        assert_ne!(sent(7, "change-1"), "change-1");
    }

    #[test]
    fn the_longest_key_still_gives_one_the_api_takes() {
        assert!(is_visible_key(&sent(i64::MAX, &"k".repeat(128))));
    }

    #[test]
    fn a_read_gets_no_key() {
        let mut headers = HeaderMap::new();
        keep_apart(&mut headers, AgentKeyId(7)).unwrap();
        assert!(headers.is_empty());
    }
}
