// SPDX-License-Identifier: AGPL-3.0-only
//! Sending a [`Prepared`] call over reqwest, retrying as [`crate::RetryPolicy`] allows. The same
//! request goes out on every try, idempotency key included. On native targets each try has the
//! client's timeout and the wait is tokio's timer; in a browser the wait is a `setTimeout`
//! future and a try ends when `fetch` gives up (reqwest's `fetch` transport takes no timeout
//! here).

use std::time::Duration;

use erpcraft_api::REQUEST_ID_HEADER;
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::error::ClientError;
use crate::retry::{Outcome, RetryPolicy, next_delay};
use crate::wire::{Answer, Prepared, REPLAYED_HEADER};

/// How calls are sent: the HTTP client, the retry policy and the time each try may take.
#[derive(Debug, Clone)]
pub(crate) struct Transport {
    /// The HTTP client, shared by clones.
    pub(crate) http: reqwest::Client,
    /// When to retry.
    pub(crate) policy: RetryPolicy,
    /// How long one try may take (native targets only).
    pub(crate) timeout: Duration,
}

impl Transport {
    /// Sends `prepared`, retrying a connection failure, `503` and `429`, and returns the last
    /// answer, whatever its status.
    ///
    /// # Errors
    /// [`ClientError::Transport`] when no answer came (after the retries a connection failure
    /// allows).
    pub(crate) async fn send(&self, prepared: &Prepared) -> Result<Answer, ClientError> {
        let mut retry = 0_u32;
        loop {
            let wait = match self.request(prepared).send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = header(response.headers(), RETRY_AFTER.as_str());
                    let outcome = Outcome::Answered { status, retry_after: retry_after.as_deref() };
                    match next_delay(&self.policy, retry, outcome) {
                        Some(wait) => wait,
                        None => return read(response).await,
                    }
                }
                Err(error) => {
                    let wait = if is_connect_failure(&error) {
                        next_delay(&self.policy, retry, Outcome::ConnectFailed)
                    } else {
                        None
                    };
                    match wait {
                        Some(wait) => wait,
                        None => return Err(ClientError::Transport(error)),
                    }
                }
            };
            sleep(wait).await;
            retry = retry.saturating_add(1);
        }
    }

    /// One try of `prepared`.
    fn request(&self, prepared: &Prepared) -> reqwest::RequestBuilder {
        let mut request = self.http.request(prepared.method.clone(), prepared.url.as_str());
        for (name, value) in &prepared.headers {
            request = request.header(*name, value.as_str());
        }
        if let Some(body) = &prepared.body {
            request = request.body(body.clone());
        }
        with_timeout(request, self.timeout)
    }
}

/// The answer's status, headers that matter, and body.
async fn read(response: reqwest::Response) -> Result<Answer, ClientError> {
    let status = response.status().as_u16();
    let request_id = header(response.headers(), REQUEST_ID_HEADER);
    let replayed = header(response.headers(), REPLAYED_HEADER).is_some_and(|value| value == "true");
    let body = response.bytes().await.map_err(ClientError::Transport)?.to_vec();
    Ok(Answer { status, request_id, replayed, body })
}

/// Header `name` as text, if present and visible ASCII.
fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
}

#[cfg(not(target_arch = "wasm32"))]
fn with_timeout(request: reqwest::RequestBuilder, timeout: Duration) -> reqwest::RequestBuilder {
    request.timeout(timeout)
}

#[cfg(target_arch = "wasm32")]
fn with_timeout(request: reqwest::RequestBuilder, _timeout: Duration) -> reqwest::RequestBuilder {
    request
}

/// Whether no connection could be made, so the request never reached the server.
#[cfg(not(target_arch = "wasm32"))]
fn is_connect_failure(error: &reqwest::Error) -> bool {
    error.is_connect()
}

/// Whether `fetch` failed before an answer: in a browser that is a network failure (reqwest's
/// `fetch` transport reports no finer reason).
#[cfg(target_arch = "wasm32")]
fn is_connect_failure(error: &reqwest::Error) -> bool {
    error.is_request()
}

#[cfg(not(target_arch = "wasm32"))]
async fn sleep(wait: Duration) {
    tokio::time::sleep(wait).await;
}

#[cfg(target_arch = "wasm32")]
async fn sleep(wait: Duration) {
    gloo_timers::future::sleep(wait).await;
}
