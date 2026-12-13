// SPDX-License-Identifier: AGPL-3.0-only
//! The descriptions of record types on [`Client`], which a UI draws its generic list and form
//! screens from: the record types the caller has any right on, and one record type's views with
//! the caller's rights and each field's access. Both are signed reads.

use erpcraft_api::{RECORD_TYPES_PATH, RecordTypeDescription, RecordTypeSummary};
use reqwest::Method;

use crate::client::Client;
use crate::error::ClientError;
use crate::path::record_type_description_path;
use crate::wire::decode;

impl Client {
    /// The standalone and single record types the caller has any right on, ordered by name,
    /// each with its label, route path, kind and the caller's rights
    /// (`GET /api/v1/meta/record-types`). Not paged: the server's schema bounds the list.
    ///
    /// # Errors
    /// [`ClientError::NotSignedIn`], and the server's refusals ([`ClientError::Api`]).
    pub async fn record_types(&self) -> Result<Vec<RecordTypeSummary>, ClientError> {
        let call = self.call(Method::GET, RECORD_TYPES_PATH, (self.signed()?, None));
        Ok(decode::<Vec<RecordTypeSummary>>(self.exchange_record(call).await?)?.data)
    }

    /// Record type `name`'s description (`GET /api/v1/meta/record-types/<name>`): its list view
    /// (none for a single record type), its form view, the caller's rights and each field's
    /// access. `name` is the record type's identifier (`company`), as
    /// [`RecordTypeSummary::name`] gives it.
    ///
    /// # Errors
    /// [`ClientError::InvalidPath`] for a name that is not lower case letters, digits and `_`,
    /// [`ClientError::NotSignedIn`], and the server's refusals ([`ClientError::Api`]):
    /// `NOT_FOUND` alike for a record type the caller has no right on, a child record type and
    /// a name no record type has.
    pub async fn record_type(&self, name: &str) -> Result<RecordTypeDescription, ClientError> {
        let path = record_type_description_path(name)?;
        let call = self.call(Method::GET, &path, (self.signed()?, None));
        Ok(decode::<RecordTypeDescription>(self.exchange_record(call).await?)?.data)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    use erpcraft_api::{RecordTypeKind, Rights};

    use super::*;

    /// Answers the one request `listener` accepts with `body` (a `200`), then closes; returns
    /// the request's head (request line and headers), lower-cased.
    fn serve_once(listener: TcpListener, body: &'static str) -> JoinHandle<String> {
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let status = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
            let answer = format!("{status}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
            head.to_ascii_lowercase()
        })
    }

    fn client_of(listener: &TcpListener) -> Client {
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = Client::new(&base).unwrap().with_retry_policy(crate::RetryPolicy::NONE);
        client.with_api_key("acme", "key-1")
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_record_types_are_read_from_the_meta_list() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client_of(&listener);
        let body = r#"{"data": [{"name": "company", "label": "Company", "path": "companies",
            "kind": "standalone", "rights": {"read": true, "write": true}, "owner_only": {}}],
            "error": null, "meta": {"request_id": "r1", "cursor": null, "has_more": null}}"#;
        let server = serve_once(listener, body);
        let listed = client.record_types().await.unwrap();
        let head = server.join().unwrap();
        assert!(head.starts_with("get /api/v1/meta/record-types http/1.1\r\n"), "{head}");
        assert!(head.contains("authorization: bearer key-1\r\n"), "{head}");
        assert!(head.contains("x-tenant: acme\r\n"), "{head}");
        assert!(!head.contains("idempotency-key"), "{head}");
        let expected = RecordTypeSummary {
            name: "company".to_owned(),
            label: "Company".to_owned(),
            path: "companies".to_owned(),
            kind: RecordTypeKind::Standalone,
            rights: Rights { read: true, write: true, ..Rights::default() },
            owner_only: Rights::default(),
        };
        assert_eq!(listed, [expected]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn one_record_types_description_is_read_by_name() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client_of(&listener);
        let body = r#"{"data": {"name": "tenant_settings", "label": "Tenant Settings",
            "path": "tenant-settings", "kind": "single", "rights": {"read": true},
            "owner_only": {}, "list_view": null,
            "form_view": {"record_type": "tenant_settings", "label": "Tenant Settings",
                          "sections": []},
            "fields": []},
            "error": null, "meta": {"request_id": "r2", "cursor": null, "has_more": null}}"#;
        let server = serve_once(listener, body);
        let described = client.record_type("tenant_settings").await.unwrap();
        let head = server.join().unwrap();
        let line = "get /api/v1/meta/record-types/tenant_settings http/1.1\r\n";
        assert!(head.starts_with(line), "{head}");
        assert_eq!((described.kind, described.list_view), (RecordTypeKind::Single, None));
        assert_eq!(described.form_view.label, "Tenant Settings");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_name_that_is_not_an_identifier_or_no_credentials_send_nothing() {
        // Nothing listens on that port: a request would fail as a transport error.
        let base = crate::loopback::closed_base();
        let signed = Client::new(&base).unwrap().with_api_key("acme", "key-1");
        for name in ["", "Company", "../auth", "a-b", "a b", "a/b"] {
            let refused = signed.record_type(name).await;
            assert!(matches!(refused, Err(ClientError::InvalidPath(_))), "{name:?}");
        }
        let anonymous = Client::new(&base).unwrap();
        assert!(matches!(anonymous.record_types().await, Err(ClientError::NotSignedIn)));
        let refused = anonymous.record_type("company").await;
        assert!(matches!(refused, Err(ClientError::NotSignedIn)));
    }
}
