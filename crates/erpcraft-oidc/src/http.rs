// SPDX-License-Identifier: AGPL-3.0-only
//! Asking the provider: every request has a time limit, follows no redirect (a code or a secret
//! never goes to an address the published document did not give), goes straight to the provider
//! whatever proxy the environment names, and reads at most a fixed number of bytes.

use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use url::Url;

use crate::error::{OidcError, Resource};

/// How the program names itself; some providers refuse a request that does not.
const USER_AGENT: &str = "erpcraft";

/// The limits of every request to a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpLimits {
    /// The longest a connection may take to open: 3 s by default.
    pub connect_timeout: Duration,
    /// The longest a request may take, its answer's body included: 5 s by default, so that the
    /// four requests a sign-in may need fit in the API server's own time limit.
    pub timeout: Duration,
    /// The largest answer read, in bytes: 256 KiB by default, several times the size of a large
    /// provider's keys with their certificates.
    pub max_answer_bytes: usize,
}

impl Default for HttpLimits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(3),
            timeout: Duration::from_secs(5),
            max_answer_bytes: 262_144,
        }
    }
}

/// The HTTP client and its limits.
pub(crate) struct Http {
    client: Client,
    max_answer_bytes: usize,
}

impl Http {
    /// A client that keeps to `limits`.
    pub(crate) fn new(limits: HttpLimits) -> Result<Self, OidcError> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .redirect(Policy::none())
            .no_proxy()
            .connect_timeout(limits.connect_timeout)
            .timeout(limits.timeout)
            .build()
            .map_err(OidcError::HttpClient)?;
        Ok(Self { client, max_answer_bytes: limits.max_answer_bytes })
    }

    /// The body at `url`, which must answer with a success.
    pub(crate) async fn get(&self, resource: Resource, url: &Url) -> Result<Vec<u8>, OidcError> {
        let (status, body) = self.send(resource, self.client.get(url.clone())).await?;
        if !status.is_success() {
            return Err(OidcError::Status { resource, status: status.as_u16() });
        }
        Ok(body)
    }

    /// A `POST` to `url`, to be completed and given to [`Http::send`].
    pub(crate) fn post(&self, url: &Url) -> RequestBuilder {
        self.client.post(url.clone())
    }

    /// Sends `request`: the answer's status and body, whatever the status.
    pub(crate) async fn send(
        &self,
        resource: Resource,
        request: RequestBuilder,
    ) -> Result<(StatusCode, Vec<u8>), OidcError> {
        let unreachable = |source: reqwest::Error| OidcError::Unreachable {
            resource,
            source: source.without_url(),
        };
        let response = request.send().await.map_err(unreachable)?;
        let status = response.status();
        let body = read_body(response, self.max_answer_bytes).await.map_err(unreachable)?;
        Ok((status, body.ok_or(OidcError::TooLarge(resource))?))
    }
}

/// The body, chunk by chunk; `None` as soon as it passes `limit`.
async fn read_body(
    mut response: Response,
    limit: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len().saturating_add(chunk.len()) > limit {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}
