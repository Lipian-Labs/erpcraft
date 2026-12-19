// SPDX-License-Identifier: AGPL-3.0-only
//! Sending a [`Prepared`] call over reqwest, retrying as [`crate::RetryPolicy`] allows. The same
//! request goes out on every try, idempotency key included. On native targets each try has the
//! client's timeout and the wait is tokio's timer; in a browser the wait is a `setTimeout`
//! future, split so no one timer exceeds its range, and a try ends when `fetch` gives up
//! (reqwest's `fetch` transport takes no timeout here). No retry starts after the policy's
//! deadline for the call (`max_elapsed`), measured from the start of its first try
//! ([`crate::elapsed`]); a single try that outlasts it is still answered, and then the last
//! failure is returned with no retry after it. The deadline is checked before each wait (the
//! wait must end by it) and again after (a timer may fire late, a machine may sleep): past it
//! then, the outcome before the wait is returned. An answer that will be retried is held
//! through the wait with its body unread, and the body is read only if that answer is the one
//! returned, so a retry never waits on a body; that late read waits at most
//! [`HELD_BODY_WAIT`] (in a browser nothing else bounds it), and a body that can no longer be
//! read then, or does not arrive in time, is [`ClientError::BodyUnread`], with the answer's
//! status. Where the time cannot be measured (a
//! browser without `performance.now()`), the first try's outcome is returned and nothing is
//! retried.
//!
//! A keyed write keeps, across its tries, whether any of them may have been applied
//! ([`Mark`]): once one may have (a server error, no answer after sending), the outcome the
//! call returns says so too ([`Answer::call_uncertain`], and
//! [`ClientError::EarlierTryMayHaveApplied`] around an error that alone would not), until a
//! success settles it.
//!
//! An answer's body is read up to a limit: the client's (`max_body`), or for a successful
//! answer a call's own when it sets one (a download's), so a refusal is always read under the
//! client's limit and keeps its code. Natively it is read chunk by chunk and abandoned as soon
//! as it passes the limit; in a browser reqwest gives the body only whole, so a body that
//! announces a larger `Content-Length` is refused before it is read, and one without is checked
//! once read.

use std::future::Future;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use erpcraft_api::{ETAG_HEADER, REQUEST_ID_HEADER, RecordVersion};
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::elapsed::{CallStart, Elapsed};
use crate::error::{ClientError, UnreadCause};
use crate::media::FileHeaders;
use crate::retry::{Outcome, RetryPolicy, may_send_after_wait, next_retry};
use crate::uncertainty::Mark;
use crate::wire::{Answer, Prepared, REPLAYED_HEADER, is_write};

/// The largest answer body read by default: 8 MiB, far above any page of records.
pub const DEFAULT_MAX_BODY: usize = 8_388_608;

/// The range of successful statuses, whose body a call's own limit applies to.
const SUCCESS: std::ops::Range<u16> = 200..300;

/// The longest the body of an answer held through a wait is waited for, once the deadline has
/// made that answer the call's outcome: a few seconds, as the answer has been in for the whole
/// wait and its status, request id and key must not be withheld by a body that never comes.
pub(crate) const HELD_BODY_WAIT: Duration = Duration::from_secs(5);

/// What came of one try: the call's result, or a wait before the next try with the try's
/// outcome held, to return if the deadline passes during the wait.
enum Try {
    /// Return this.
    Done(Result<Answer, ClientError>),
    /// Wait `wait`, then try again, or return `held` if the deadline has passed by then.
    Again { wait: Duration, held: Held },
}

/// A try's outcome, held through the wait before the next try.
enum Held {
    /// The answer, its body not read yet.
    Answer(reqwest::Response),
    /// The failure.
    Failed(ClientError),
}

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
    /// The largest body of a successful answer, in bytes, when a call sets its own (a
    /// download's, [`crate::Client::download_file`]); `None` reads it under `max_body` too. An
    /// answer of any other status is read under `max_body`, so a refusal keeps its code.
    pub(crate) max_success_body: Option<usize>,
    /// The longest a held answer's body is waited for ([`HELD_BODY_WAIT`]; the tests set less).
    pub(crate) held_body_wait: Duration,
}

impl Transport {
    /// Sends `prepared`, retrying a connection failure, `503` and `429`, and returns the last
    /// answer, whatever its status. A write without an idempotency key (the sign-in routes) is
    /// tried again only after a failure that certainly sent nothing: the server may have acted
    /// on a try it answered or saw, and a refresh token presented twice ends the session. No
    /// retry starts past the policy's `max_elapsed` from the start of the first try: one whose
    /// wait ends past it returns the outcome before the wait instead. Where the time cannot be
    /// measured, only the first try is sent.
    ///
    /// # Errors
    /// [`ClientError::Transport`] when no answer came (after the retries a connection failure
    /// allows), [`ClientError::BodyTooLarge`] for a body over the limit.
    pub(crate) async fn send(&self, prepared: &Prepared) -> Result<Answer, ClientError> {
        self.send_timed(prepared, &CallStart::now()).await
    }

    /// [`Transport::send`], with the time the call's tries have taken read from `started`.
    async fn send_timed(
        &self,
        prepared: &Prepared,
        started: &(dyn Elapsed + Sync),
    ) -> Result<Answer, ClientError> {
        let mut retry = 0_u32;
        // Whether a try of this keyed write may have been applied, as far as the tries so far
        // tell; an unkeyed call is never retried after one that may have been.
        let mut uncertain = false;
        loop {
            let (outcome, mark) = self.try_once(prepared, (retry, started)).await;
            uncertain = prepared.key.is_some() && mark.update(uncertain);
            let (wait, held) = match outcome {
                Try::Done(result) => return with_uncertainty(result, uncertain),
                Try::Again { wait, held } => (wait, held),
            };
            sleep(wait).await;
            if !may_send_after_wait(&self.policy, started.elapsed()) {
                let result = match held {
                    Held::Answer(response) => self.read_held(response, prepared).await,
                    Held::Failed(error) => Err(error),
                };
                return with_uncertainty(result, uncertain);
            }
            retry = retry.saturating_add(1);
        }
    }

    /// Try number `retry` (0 for the first) of `prepared`, whether another may follow, and what
    /// it tells about whether the write was applied.
    async fn try_once(
        &self,
        prepared: &Prepared,
        tries: (u32, &(dyn Elapsed + Sync)),
    ) -> (Try, Mark) {
        let replayable = is_replayable(prepared);
        match self.request(prepared).send().await {
            Ok(response) => {
                let status = response.status().as_u16();
                let retry_after = header(response.headers(), RETRY_AFTER.as_str());
                let outcome = Outcome::Answered { status, retry_after: retry_after.as_deref() };
                let next = match self.wait_after(tries, outcome).filter(|_| replayable) {
                    // Held unread: the retry must not wait on the body.
                    Some(wait) => Try::Again { wait, held: Held::Answer(response) },
                    None => Try::Done(self.read(response, prepared).await),
                };
                (next, Mark::of_status(status))
            }
            Err(error) => {
                let mark = Mark::of_failure(certainly_unsent(&error));
                (self.after_failure(error, (prepared, replayable), tries), mark)
            }
        }
    }

    /// What follows a try of `prepared` that failed with `error`: a wait and another try, if
    /// the failure and the policy allow one, else the failure.
    fn after_failure(
        &self,
        error: reqwest::Error,
        (prepared, replayable): (&Prepared, bool),
        tries: (u32, &(dyn Elapsed + Sync)),
    ) -> Try {
        let wait = if may_retry_failure(&error, replayable) {
            self.wait_after(tries, Outcome::ConnectFailed)
        } else {
            None
        };
        let failed = transport_error(error, prepared);
        match wait {
            Some(wait) => Try::Again { wait, held: Held::Failed(failed) },
            None => Try::Done(Err(failed)),
        }
    }

    /// The wait before retry number `retry` after `outcome`, as [`next_retry`] decides when the
    /// call's tries have taken what `started` says; `None` if that cannot be measured.
    fn wait_after(
        &self,
        (retry, started): (u32, &(dyn Elapsed + Sync)),
        outcome: Outcome<'_>,
    ) -> Option<Duration> {
        let elapsed = started.elapsed()?;
        next_retry(&self.policy, (retry, elapsed), outcome)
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

    /// [`Transport::read`] of an answer held through a wait, waiting at most `held_body_wait`
    /// for it: a body that can no longer be read (natively the try's timeout runs on through the
    /// wait; the server may have closed the connection), as for any answer, or that does not
    /// arrive in time is [`ClientError::BodyUnread`], with the answer's status and request id.
    async fn read_held(
        &self,
        response: reqwest::Response,
        prepared: &Prepared,
    ) -> Result<Answer, ClientError> {
        let status = response.status().as_u16();
        let request_id = header(response.headers(), REQUEST_ID_HEADER);
        match within(self.held_body_wait, self.read(response, prepared)).await {
            Some(read) => read,
            None => Err(ClientError::BodyUnread {
                status,
                request_id,
                source: UnreadCause::TimedOut(self.held_body_wait),
                idempotency_key: prepared.key.clone(),
            }),
        }
    }

    /// The answer's status, the headers that matter, and its body, up to the limit. A body that
    /// fails to arrive whole (cut short, the try's timeout) is [`ClientError::BodyUnread`] with
    /// the answer's status, not [`ClientError::Transport`]: the status still tells whether the
    /// write was applied (a `201` whose body was lost was).
    async fn read(
        &self,
        response: reqwest::Response,
        prepared: &Prepared,
    ) -> Result<Answer, ClientError> {
        let status = response.status().as_u16();
        let request_id = header(response.headers(), REQUEST_ID_HEADER);
        let replayed =
            header(response.headers(), REPLAYED_HEADER).is_some_and(|value| value == "true");
        let version = header(response.headers(), ETAG_HEADER)
            .and_then(|value| RecordVersion::from_entity_tag(&value));
        let limit = self.body_limit(status);
        let too_large =
            || ClientError::BodyTooLarge { status, limit, idempotency_key: prepared.key.clone() };
        let file = FileHeaders::of(response.headers(), response.content_length());
        // A length too large for a `usize` (a browser's 32 bits) is over any limit too.
        let over = |length: u64| usize::try_from(length).ok().is_none_or(|n| n > limit);
        if file.content_length.is_some_and(over) {
            return Err(too_large());
        }
        let unread = |source| ClientError::BodyUnread {
            status,
            request_id: request_id.clone(),
            source: UnreadCause::Failed(source),
            idempotency_key: prepared.key.clone(),
        };
        let body = read_body(response, limit).await.map_err(unread)?.ok_or_else(too_large)?;
        let key = prepared.key.clone();
        let call_uncertain = false;
        Ok(Answer { status, request_id, replayed, version, body, file, key, call_uncertain })
    }

    /// The largest body read of an answer with `status`: the call's own limit for a success
    /// when it set one, else the client's.
    fn body_limit(&self, status: u16) -> usize {
        match self.max_success_body {
            Some(limit) if SUCCESS.contains(&status) => limit,
            Some(_) | None => self.max_body,
        }
    }
}

/// `future`'s output if it is ready within `limit`, else `None` (and `future` is dropped). The
/// timer is the crate's [`sleep`] (tokio's natively, browser timers in wasm), so the same race
/// runs on both targets and the native tests exercise the browser's too.
async fn within<F: Future>(limit: Duration, future: F) -> Option<F::Output> {
    let mut future = pin!(future);
    let mut timer = pin!(sleep(limit));
    std::future::poll_fn(|context| {
        if let Poll::Ready(output) = future.as_mut().poll(context) {
            return Poll::Ready(Some(output));
        }
        timer.as_mut().poll(context).map(|()| None)
    })
    .await
}

/// The call's outcome, marked with whether a try of it may have been applied (`uncertain`): an
/// answer carries the flag to its decoding, and an error that alone would say the write was not
/// applied is wrapped in [`ClientError::EarlierTryMayHaveApplied`].
fn with_uncertainty(
    result: Result<Answer, ClientError>,
    uncertain: bool,
) -> Result<Answer, ClientError> {
    match result {
        Ok(answer) => Ok(Answer { call_uncertain: uncertain, ..answer }),
        Err(error) => Err(error.after_uncertain_try(uncertain)),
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
            precondition: None,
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

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
#[path = "deadline_tests.rs"]
mod deadline_tests;
