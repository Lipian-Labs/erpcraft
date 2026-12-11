// SPDX-License-Identifier: AGPL-3.0-only
//! The one shape of every response.

use serde::{Deserialize, Serialize};

use crate::error::ApiError;

/// Every response's body: exactly one of `data` and `error` is set, except a successful delete
/// (`204`), which has no body at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope<T> {
    /// What was asked for; `null` on failure.
    pub data: Option<T>,
    /// Why it failed; `null` on success.
    pub error: Option<ApiError>,
    /// About the response itself.
    pub meta: Meta,
}

impl<T> Envelope<T> {
    /// A successful response.
    pub fn ok(data: T, meta: Meta) -> Self {
        Self { data: Some(data), error: None, meta }
    }

    /// A failed response.
    pub fn failed(error: ApiError, meta: Meta) -> Self {
        Self { data: None, error: Some(error), meta }
    }
}

/// About a response: its request id and, for a list, where the next page starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    /// The request's id, the same as the response's request-id header.
    pub request_id: String,
    /// For a list with more records: the cursor of the next page. `null` otherwise.
    pub cursor: Option<String>,
    /// For a list: whether more records follow. `null` for anything but a list.
    pub has_more: Option<bool>,
}

impl Meta {
    /// The meta of a response that is not a list.
    pub fn of(request_id: impl Into<String>) -> Self {
        Self { request_id: request_id.into(), cursor: None, has_more: None }
    }

    /// The meta of one page of a list; `next` is the cursor of the next page, if there is one.
    pub fn page(request_id: impl Into<String>, next: Option<String>) -> Self {
        let has_more = Some(next.is_some());
        Self { request_id: request_id.into(), cursor: next, has_more }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn every_key_is_present_and_absent_values_are_null() {
        let ok = serde_json::to_string(&Envelope::ok(1, Meta::of("r1"))).unwrap();
        assert_eq!(
            ok,
            r#"{"data":1,"error":null,"meta":{"request_id":"r1","cursor":null,"has_more":null}}"#
        );
        let error = ApiError::new(ErrorCode::NotFound, "No such company.");
        let failed = Envelope::<()>::failed(error, Meta::page("r2", Some("c".to_owned())));
        assert_eq!(
            serde_json::to_string(&failed).unwrap(),
            concat!(
                r#"{"data":null,"error":{"code":"NOT_FOUND","message":"No such company.","#,
                r#""details":[]},"meta":{"request_id":"r2","cursor":"c","has_more":true}}"#
            )
        );
    }

    #[test]
    fn an_envelope_reads_back_as_it_was_written() {
        let page = Envelope::ok(vec!["a".to_owned()], Meta::page("r", None));
        let text = serde_json::to_string(&page).unwrap();
        assert_eq!(serde_json::from_str::<Envelope<Vec<String>>>(&text).unwrap(), page);
        assert_eq!(page.meta.has_more, Some(false));
    }
}
