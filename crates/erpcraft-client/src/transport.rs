// SPDX-License-Identifier: AGPL-3.0-only
//! Sending a [`Prepared`] call over reqwest, retrying as [`crate::RetryPolicy`] allows. The same
//! request goes out on every try, idempotency key included. On native targets each try has the
//! client's timeout and the wait is tokio's timer; in a browser the wait is a `setTimeout`
//! future, split so no one timer exceeds its range, and a try ends when `fetch` gives up
//! (reqwest's `fetch` transport takes no timeout here).
//!
//! An answer's body is read up to a limit. Natively it is read chunk by chunk and abandoned as
//! soon as it passes the limit; in a browser reqwest gives the body only whole, so a body that
//! announces a larger `Content-Length` is refused before it is read, and one without is checked
//! once read.

use std::time::Duration;

use erpcraft_api::REQUEST_ID_HEADER;
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::error::ClientError;
use crate::retry::{Outcome, RetryPolicy, next_delay};
use crate::wire::{Answer, Prepared, REPLAYED_HEADER, is_write};

/// The largest answer body read by default: 8 MiB, far above any page of records.
pub const DEFAULT_MAX_BODY: usize = 8_388_608;

/// How calls are sent: the HTTP client, the retry policy, the time each try may take and the
/// largest body read.
#[derive(Debug, Clone)]
pub(crate) struct Transport {
    /// The HTTP client, shared by clones.
    pub(crate) http: reqwest::Client,
    /// When to retry.
    pub(crate) policy: RetryPolicy,
    /// How long one try may take (native targets only).
    pub(crate) timeout: Duration,
    /// The largest answer body read, in bytes.
    pub(crate) max_body: usize,
}

impl Transport {
    /// Sends `prepared`, retrying a connection failure, `503` and `429`, and returns the last
    /// answer, whatever its status. A write without an idempotency key (the sign-in routes) is
    /// tried again only after a failure that certainly sent nothing: the server may have acted
    /// on a try it answered or saw, and a refresh token presented twice ends the session.
    ///
    /// # Errors
    /// [`ClientError::Transport`] when no answer came (after the retries a connection failure
    /// allows), [`ClientError::BodyTooLarge`] for a body over the limit.
    pub(crate) async fn send(&self, prepared: &Prepared) -> Result<Answer, ClientError> {
        let replayable = is_replayable(prepared);
        let mut retry = 0_u32;
        loop {
            let wait = match self.request(prepared).send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let retry_after = header(response.headers(), RETRY_AFTER.as_str());
                    let outcome = Outcome::Answered { status, retry_after: retry_after.as_deref() };
                    match next_delay(&self.policy, retry, outcome).filter(|_| replayable) {
                        Some(wait) => wait,
                        None => return self.read(response, prepared).await,
                    }
                }
                Err(error) => {
                    let wait = if may_retry_failure(&error, replayable) {
                        next_delay(&self.policy, retry, Outcome::ConnectFailed)
                    } else {
                        None
                    };
                    match wait {
                        Some(wait) => wait,
                        None => return Err(transport_error(error, prepared)),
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

    /// The answer's status, the headers that matter, and its body, up to the limit.
    async fn read(
        &self,
        response: reqwest::Response,
        prepared: &Prepared,
    ) -> Result<Answer, ClientError> {
        let status = response.status().as_u16();
        let request_id = header(response.headers(), REQUEST_ID_HEADER);
        let replayed =
            header(response.headers(), REPLAYED_HEADER).is_some_and(|value| value == "true");
        let too_large = || ClientError::BodyTooLarge {
            status,
            limit: self.max_body,
            idempotency_key: prepared.key.clone(),
        };
        let announced = response.content_length().and_then(|length| usize::try_from(length).ok());
        if announced.is_some_and(|length| length > self.max_body) {
            return Err(too_large());
        }
        let body = read_body(response, self.max_body)
            .await
            .map_err(|error| transport_error(error, prepared))?
            .ok_or_else(too_large)?;
        Ok(Answer { status, request_id, replayed, body, key: prepared.key.clone() })
    }
}

/// `error` with the key of the request it failed.
fn transport_error(source: reqwest::Error, prepared: &Prepared) -> ClientError {
    ClientError::Transport { source, idempotency_key: prepared.key.clone() }
}

/// Header `name` as text, if present and visible ASCII.
fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
}

/// Whether `body`, so far, still fits `limit` once `more` bytes are added.
fn fits(body: &[u8], more: usize, limit: usize) -> bool {
    body.len().checked_add(more).is_some_and(|length| length <= limit)
}

/// The body, chunk by chunk; `None` as soon as it passes `limit`.
#[cfg(not(target_arch = "wasm32"))]
async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if !fits(&body, chunk.len(), limit) {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

/// The body, whole (reqwest's `fetch` transport gives no chunks); `None` if it passes `limit`.
#[cfg(target_arch = "wasm32")]
async fn read_body(
    response: reqwest::Response,
    limit: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let body = response.bytes().await?;
    Ok(fits(&[], body.len(), limit).then(|| body.to_vec()))
}

#[cfg(not(target_arch = "wasm32"))]
fn with_timeout(request: reqwest::RequestBuilder, timeout: Duration) -> reqwest::RequestBuilder {
    request.timeout(timeout)
}

#[cfg(target_arch = "wasm32")]
fn with_timeout(request: reqwest::RequestBuilder, _timeout: Duration) -> reqwest::RequestBuilder {
    request
}

/// Whether a try of `prepared` may be sent again whatever came of the first: a read, or a write
/// with its idempotency key, which the server applies once.
fn is_replayable(prepared: &Prepared) -> bool {
    prepared.key.is_some() || !is_write(&prepared.method)
}

/// Whether the failure `error` allows another try: no connection, and for a call that is not
/// replayable, certainly nothing sent (in a browser, a `fetch` failure may come after sending).
fn may_retry_failure(error: &reqwest::Error, replayable: bool) -> bool {
    is_connect_failure(error) && (replayable || certainly_unsent(error))
}

/// Whether `error` certainly happened before any byte of the request was sent: natively, the
/// request could not be built or no connection (TCP, then TLS) was made.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn certainly_unsent(error: &reqwest::Error) -> bool {
    error.is_builder() || error.is_connect()
}

/// Whether `error` certainly happened before the request was sent: in a browser only a request
/// that could not be built, since `fetch` reports every network failure alike, before or after
/// sending.
#[cfg(target_arch = "wasm32")]
pub(crate) fn certainly_unsent(error: &reqwest::Error) -> bool {
    error.is_builder()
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

/// The longest one browser timer may wait: `gloo-timers` takes whole milliseconds as a `u32`
/// and panics above.
#[cfg(any(target_arch = "wasm32", test))]
const MAX_TIMER_STEP: Duration = Duration::from_millis(4_294_967_295);

/// The next timer's wait for `remaining`: all of it, or as much as one timer can take.
#[cfg(any(target_arch = "wasm32", test))]
fn timer_step(remaining: Duration) -> Duration {
    remaining.min(MAX_TIMER_STEP)
}

/// Waits `wait`: tokio's timer natively (the caller's runtime drives it).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn sleep(wait: Duration) {
    tokio::time::sleep(wait).await;
}

/// Waits `wait`: browser timers, each within the range one timer takes.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn sleep(wait: Duration) {
    let mut remaining = wait;
    while !remaining.is_zero() {
        let step = timer_step(remaining);
        gloo_timers::future::sleep(step).await;
        remaining = remaining.saturating_sub(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_split_into_steps_one_browser_timer_can_take() {
        assert_eq!(timer_step(Duration::from_millis(250)), Duration::from_millis(250));
        assert_eq!(timer_step(Duration::MAX), MAX_TIMER_STEP);
        let step = u32::try_from(timer_step(Duration::from_secs(u64::MAX)).as_millis());
        assert_eq!(step, Ok(u32::MAX));
        let mut remaining = MAX_TIMER_STEP.saturating_add(Duration::from_millis(5));
        let mut steps = Vec::new();
        while !remaining.is_zero() {
            let step = timer_step(remaining);
            steps.push(step);
            remaining = remaining.saturating_sub(step);
        }
        assert_eq!(steps, [MAX_TIMER_STEP, Duration::from_millis(5)]);
    }

    #[test]
    fn only_reads_and_keyed_writes_are_replayable() {
        let call = |method| crate::wire::Call {
            method,
            url: "http://127.0.0.1/api/v1/auth/refresh".to_owned(),
            signature: crate::wire::Signature::Anonymous,
            body: None,
        };
        let key = crate::key::IdempotencyKey::parse("k-1").unwrap();
        assert!(is_replayable(&crate::wire::prepare(call(reqwest::Method::GET), None)));
        assert!(is_replayable(&crate::wire::prepare(call(reqwest::Method::POST), Some(key))));
        assert!(!is_replayable(&crate::wire::prepare(call(reqwest::Method::POST), None)));
    }

    #[test]
    fn a_body_fits_up_to_the_limit_and_not_a_byte_more() {
        assert!(fits(&[0; 6], 2, 8));
        assert!(!fits(&[0; 6], 3, 8));
        assert!(!fits(&[0; 1], usize::MAX, usize::MAX));
        assert_eq!(DEFAULT_MAX_BODY, 8_usize.saturating_mul(1024).saturating_mul(1024));
    }
}
