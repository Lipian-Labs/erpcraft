// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with a tenant's LDAP directory (#103): the directory's user name and password,
//! typed in the program's own form and sent to the server, which checks them against the
//! directory. No browser, no code: the answer is a session, kept as a password sign-in's is.

use erpcraft_api::{DIRECTORY_SIGN_IN_PATH, DirectorySignInRequest, SessionResponse};
use reqwest::Method;

use crate::client::{Client, to_json};
use crate::credentials::Credentials;
use crate::error::ClientError;
use crate::wire::{Signature, decode};

impl Client {
    /// Signs in with the directory of `request.tenant` (`POST /api/v1/auth/directory/sign-in`)
    /// and keeps the session as [`Client::sign_in`] does (a new generation and lineage, so a
    /// [`crate::BoundClient`] of the session before is no longer current). The request is
    /// consumed, so its password is not kept here.
    ///
    /// # Errors
    /// [`ClientError::Api`] when the server refuses: `UNAUTHENTICATED` for a wrong user name or
    /// password (or anything the person cannot tell from one), `FORBIDDEN` when the directory's
    /// account goes with no user of the tenant, `NOT_FOUND` when the tenant has no directory,
    /// `RATE_LIMITED`, and `UNAVAILABLE` when the directory could not answer; the other errors of
    /// any call. The credentials are then unchanged.
    pub async fn directory_sign_in(
        &self,
        request: DirectorySignInRequest,
    ) -> Result<SessionResponse, ClientError> {
        let body = to_json(&request)?;
        let tenant = request.tenant;
        let call = self.call(Method::POST, DIRECTORY_SIGN_IN_PATH, (Signature::Anonymous, body));
        let session: SessionResponse = decode(self.exchange(call).await?)?.data;
        let credentials = Credentials::Session { tenant, session: session.clone() };
        self.session_state().with(|store| store.set(credentials));
        Ok(session)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use erpcraft_api::ErrorCode;
    use serde_json::{Value, json};

    use super::*;
    use crate::loopback::{Canned, envelope, listener_and_client, serve};

    fn request() -> DirectorySignInRequest {
        DirectorySignInRequest {
            tenant: "acme".to_owned(),
            user_name: "CONTOSO\\ana".to_owned(),
            password: "Correct horse 1".to_owned(),
            code: None,
        }
    }

    fn refusal(status: &'static str, code: &str) -> Canned {
        let meta = json!({"request_id": "r9", "cursor": null, "has_more": null});
        let error = json!({"code": code, "message": "Refused.", "details": []});
        let body = json!({"data": null, "error": error, "meta": meta}).to_string();
        Canned::Answer { status, headers: String::new(), body }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_directory_sign_in_sends_the_name_and_password_and_keeps_the_session() {
        let (listener, client) = listener_and_client();
        let session = json!({
            "access_token": "secret-access-3",
            "access_expires_at": "2026-12-15T10:00:00Z",
            "refresh_token": "secret-refresh-3",
            "refresh_expires_at": "2026-12-22T10:00:00Z",
        });
        let server = serve(listener, vec![Canned::ok("", envelope(&session))]);
        let answer = client.directory_sign_in(request()).await.unwrap();
        assert_eq!(answer.access_token, "secret-access-3");
        assert!(client.is_signed_in());
        let sent = server.join().unwrap();
        assert!(
            sent[0].head.starts_with("post /api/v1/auth/directory/sign-in "),
            "{}",
            sent[0].head
        );
        assert!(!sent[0].head.contains("authorization:") && !sent[0].head.contains("x-tenant"));
        let body: Value = serde_json::from_str(&sent[0].body).unwrap();
        let expected =
            json!({"tenant": "acme", "user_name": "CONTOSO\\ana", "password": "Correct horse 1"});
        assert_eq!(body, expected);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn each_refusal_keeps_its_code_and_leaves_the_credentials_as_they_were() {
        let refusals = [
            ("401 Unauthorized", "UNAUTHENTICATED", ErrorCode::Unauthenticated),
            ("403 Forbidden", "FORBIDDEN", ErrorCode::Forbidden),
            ("404 Not Found", "NOT_FOUND", ErrorCode::NotFound),
            ("429 Too Many Requests", "RATE_LIMITED", ErrorCode::RateLimited),
            ("503 Service Unavailable", "UNAVAILABLE", ErrorCode::Unavailable),
        ];
        for (status, word, code) in refusals {
            let (listener, client) = listener_and_client();
            let server = serve(listener, vec![refusal(status, word)]);
            let before = client.session_state().with(|store| store.stamp());
            let error = client.directory_sign_in(request()).await.unwrap_err();
            assert_eq!(error.code(), Some(code), "{status}");
            assert_eq!(client.session_state().with(|store| store.stamp()), before);
            assert!(!client.is_signed_in());
            assert!(!format!("{error} {error:?}").contains("Correct horse"), "{status}");
            server.join().unwrap();
        }
    }
}
