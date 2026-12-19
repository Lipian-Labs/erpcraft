// SPDX-License-Identifier: AGPL-3.0-only
//! [`Client::user_activity`]: what one user did, their audit rows across records, newest first,
//! a page at a time (`GET /api/v1/users/<name>/activity` or `/by-id/<id>/activity`).

use erpcraft_api::{ACTIVITY_SEGMENT, ActivityEntry, ListQuery};
use reqwest::Method;

use crate::client::Client;
use crate::error::ClientError;
use crate::path::{RecordRef, list_query, record_path};
use crate::records::Page;
use crate::wire::decode;

/// The path of the users, as the server routes the User record type.
const USERS_PATH: &str = "users";

impl Client {
    /// One page of what `user` did, newest first: their own activity, or another user's with
    /// read on that user's record. Only the rows of records the caller may read now come back,
    /// each with the link values the caller may not see as `null` (named in its `hidden`). The
    /// server reads at most 1,000 rows a request, so a page is full only when those hold enough
    /// rows the caller may read: a short or empty page can still have more. Follow
    /// [`Page::cursor`] until it is `None`, even after a short or empty page. A cursor is good
    /// only for the user whose page gave it. Takes `query.cursor` and `query.limit`; filters are
    /// refused.
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`], [`ClientError::NotSignedIn`], and the server's refusals
    /// ([`ClientError::Api`]: `NOT_FOUND` for a user the caller may not read or that does not
    /// exist, `BAD_REQUEST` for a bad cursor or limit, or for filters).
    pub async fn user_activity(
        &self,
        user: RecordRef<'_>,
        query: &ListQuery,
    ) -> Result<Page<ActivityEntry>, ClientError> {
        let path =
            format!("{}/{ACTIVITY_SEGMENT}{}", record_path(USERS_PATH, user)?, list_query(query)?);
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        let reply = decode::<Vec<ActivityEntry>>(self.exchange_record(call).await?)?;
        let cursor = reply.meta.and_then(|meta| meta.cursor);
        Ok(Page { records: reply.data, cursor })
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::loopback::{Canned, listener_and_client, serve};

    fn page(cursor: Option<&str>) -> String {
        let entry = json!({
            "record_type": "company", "record_id": 4, "id": 12, "record_name": "Acme",
            "operation": "change", "actor": {"kind": "user", "user_id": 3},
            "agent_key_id": null, "at": "2026-12-11T10:00:00Z",
            "changes": {"fields": [], "rows": []}, "hidden": []
        });
        let meta = json!({"request_id": "r1", "cursor": cursor, "has_more": cursor.is_some()});
        json!({"data": [entry], "error": null, "meta": meta}).to_string()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_users_activity_is_read_by_name_or_id_a_page_at_a_time() {
        let (listener, client) = listener_and_client();
        let client = client.with_api_key("acme", "key-1");
        let answers = vec![Canned::ok("", page(Some("12"))), Canned::ok("", page(None))];
        let server = serve(listener, answers);
        let query = ListQuery::default();
        let first = client.user_activity(RecordRef::Name("ana@example.com"), &query).await.unwrap();
        assert_eq!(first.cursor.as_deref(), Some("12"));
        let row = first.records.first().unwrap();
        assert_eq!((row.record_type.as_str(), row.record_id, row.entry.id), ("company", 4, 12));
        let query = ListQuery { cursor: first.cursor.clone(), limit: Some(5), filters: Vec::new() };
        let next = client.user_activity(RecordRef::Id(9), &query).await.unwrap();
        assert!(!next.has_more());
        let sent = server.join().unwrap();
        let by_name = "get /api/v1/users/ana%40example.com/activity ";
        assert!(sent[0].head.starts_with(by_name), "{sent:?}");
        let by_id = "get /api/v1/users/by-id/9/activity?cursor=12&limit=5 ";
        assert!(sent[1].head.starts_with(by_id), "{sent:?}");
        assert!(!sent[0].head.contains("idempotency-key"), "{sent:?}");
    }
}
