// SPDX-License-Identifier: AGPL-3.0-only
//! Sending a [`Prepared`] call over reqwest, retrying as [`crate::RetryPolicy`] allows. The same
//! request goes out on every try, idempotency key included. On native targets each try has the
//! client's timeout and the wait is tokio's timer; in a browser the wait is a `setTimeout`
//! future, split so no one timer exceeds its range, and a try ends when `fetch` gives up
//! (reqwest's `fetch` transport takes no timeout here). No retry starts after the policy's
//! deadline for the call (`max_elapsed`), measured from the start of its first try
//! ([`crate::elapsed`]); a single try that outlasts it is still answered, and then the last
//! failure is returned with no retry after it. The deadline is checked before each wait (the
//! wait must end by it) and again after (a timer may fire late): past it then, the outcome
//! before the wait is returned, so an answer's body is read before the wait. Where the time
//! cannot be measured (a browser without `performance.now()`), the first try's outcome is
//! returned and nothing is retried.
//!
//! An answer's body is read up to a limit. Natively it is read chunk by chunk and abandoned as
//! soon as it passes the limit; in a browser reqwest gives the body only whole, so a body that
//! announces a larger `Content-Length` is refused before it is read, and one without is checked
//! once read.

use std::time::Duration;

use erpcraft_api::REQUEST_ID_HEADER;
use reqwest::header::{HeaderMap, RETRY_AFTER};

use crate::elapsed::{CallStart, Elapsed};
use crate::error::ClientError;
use crate::retry::{Outcome, RetryPolicy, may_send_after_wait, next_retry};
use crate::wire::{Answer, Prepared, REPLAYED_HEADER, is_write};

/// The largest answer body read by default: 8 MiB, far above any page of records.
pub const DEFAULT_MAX_BODY: usize = 8_388_608;

/// What came of one try: the call's result, or a wait before the next try with the result to
/// return if the deadline passes during the wait.
enum Try {
    /// Return this.
    Done(Result<Answer, ClientError>),
    /// Wait `wait`, then try again, or return `held` if the deadline has passed by then.
    Again { wait: Duration, held: Result<Answer, ClientError> },
}

impl Try {
    /// Again after `wait`, holding `held`, or done with `held` when there is no wait.
    fn after(wait: Option<Duration>, held: Result<Answer, ClientError>) -> Self {
        match wait {
            Some(wait) => Self::Again { wait, held },
            None => Self::Done(held),
        }
    }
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
        loop {
            let (wait, held) = match self.try_once(prepared, (retry, started)).await {
                Try::Done(result) => return result,
                Try::Again { wait, held } => (wait, held),
            };
            sleep(wait).await;
            if !may_send_after_wait(&self.policy, started.elapsed()) {
                return held;
            }
            retry = retry.saturating_add(1);
        }
    }

    /// Try number `retry` (0 for the first) of `prepared`, and whether another may follow.
    async fn try_once(
        &self,
        prepared: &Prepared,
        tries: (u32, &(dyn Elapsed + Sync)),
    ) -> Try {
        let replayable = is_replayable(prepared);
        match self.request(prepared).send().await {
            Ok(response) => {
                let status = response.status().as_u16();
                let retry_after = header(response.headers(), RETRY_AFTER.as_str());
                let outcome = Outcome::Answered { status, retry_after: retry_after.as_deref() };
                let wait = self.wait_after(tries, outcome).filter(|_| replayable);
                // Read now either way: the answer is what a retry past the deadline returns.
                let held = self.read(response, prepared).await;
                Try::after(wait, held)
            }
            Err(error) => {
                let wait = if may_retry_failure(&error, replayable) {
                    self.wait_after(tries, Outcome::ConnectFailed)
                } else {
                    None
                };
                let held = Err(transport_error(error, prepared));
                Try::after(wait, held)
            }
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

    /// The retry deadline through the transport, against a server on this machine that answers
    /// every try `503`. The time the call has taken comes from a fixed [`Elapsed`], never from a
    /// clock, and the waits between tries are zero.
    #[cfg(not(target_arch = "wasm32"))]
    mod deadline {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        use super::*;

        /// The deadline the tests' policy sets.
        const DEADLINE: Duration = Duration::from_secs(1);

        /// Tries after the first that the tests' policy allows.
        const RETRIES: u32 = 3;

        /// A call whose tries have taken a fixed time, whatever the clock says.
        struct Took(Duration);

        impl Elapsed for Took {
            fn elapsed(&self) -> Option<Duration> {
                Some(self.0)
            }
        }

        /// A call whose time reads `first` once, then `later` on every read after.
        struct Advancing {
            reads: AtomicUsize,
            first: Duration,
            later: Duration,
        }

        impl Elapsed for Advancing {
            fn elapsed(&self) -> Option<Duration> {
                let read = self.reads.fetch_add(1, Ordering::SeqCst);
                Some(if read == 0 { self.first } else { self.later })
            }
        }

        /// A call whose time cannot be measured, as in a browser without `performance.now()`.
        struct Unmeasured;

        impl Elapsed for Unmeasured {
            fn elapsed(&self) -> Option<Duration> {
                None
            }
        }

        /// A server answering every request `503` with no `Retry-After`, and the count of the
        /// requests it read (counted before it answers). It runs until the test binary ends.
        fn always_unavailable() -> (String, Arc<AtomicUsize>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let tries = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&tries);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut reader = BufReader::new(stream.unwrap());
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                        line.clear();
                    }
                    counted.fetch_add(1, Ordering::SeqCst);
                    let answer = "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\
                                  connection: close\r\n\r\n";
                    reader.get_mut().write_all(answer.as_bytes()).unwrap();
                }
            });
            (base, tries)
        }

        fn transport() -> Transport {
            let policy = RetryPolicy {
                max_retries: RETRIES,
                base_delay: Duration::ZERO,
                max_delay: Duration::ZERO,
                max_retry_after: Duration::ZERO,
                max_elapsed: DEADLINE,
            };
            let timeout = Duration::from_secs(5);
            Transport { http: reqwest::Client::new(), policy, timeout, max_body: DEFAULT_MAX_BODY }
        }

        /// A read of the companies at `base`, which may be sent again whatever came of a try.
        fn read_companies(base: &str) -> Prepared {
            let call = crate::wire::Call {
                method: reqwest::Method::GET,
                url: format!("{base}/api/v1/companies"),
                signature: crate::wire::Signature::Anonymous,
                body: None,
            };
            crate::wire::prepare(call, None)
        }

        #[tokio::test(flavor = "current_thread")]
        async fn no_retry_starts_once_the_deadline_has_passed() {
            let (base, tries) = always_unavailable();
            let past = Took(DEADLINE.saturating_add(Duration::from_millis(1)));
            let answer = transport().send_timed(&read_companies(&base), &past).await.unwrap();
            assert_eq!(answer.status, 503);
            assert_eq!(tries.load(Ordering::SeqCst), 1);
        }

        #[tokio::test(flavor = "current_thread")]
        async fn every_retry_starting_by_the_deadline_is_sent() {
            let (base, tries) = always_unavailable();
            let at = Took(DEADLINE);
            let answer = transport().send_timed(&read_companies(&base), &at).await.unwrap();
            assert_eq!(answer.status, 503);
            let all = usize::try_from(RETRIES).unwrap().saturating_add(1);
            assert_eq!(tries.load(Ordering::SeqCst), all);
        }

        #[tokio::test(flavor = "current_thread")]
        async fn a_retry_whose_wait_ends_past_the_deadline_returns_the_answer_before_it() {
            let (base, tries) = always_unavailable();
            // At the deadline when the first answer comes (a zero wait may start then), past it
            // once the wait is over.
            let past = DEADLINE.saturating_add(Duration::from_millis(1));
            let late = Advancing { reads: AtomicUsize::new(0), first: DEADLINE, later: past };
            let answer = transport().send_timed(&read_companies(&base), &late).await.unwrap();
            assert_eq!(answer.status, 503);
            assert_eq!(tries.load(Ordering::SeqCst), 1);
            assert_eq!(late.reads.load(Ordering::SeqCst), 2);
        }

        #[tokio::test(flavor = "current_thread")]
        async fn with_no_measure_of_time_only_the_first_try_is_sent() {
            let (base, tries) = always_unavailable();
            let answer = transport().send_timed(&read_companies(&base), &Unmeasured).await;
            assert_eq!(answer.unwrap().status, 503);
            assert_eq!(tries.load(Ordering::SeqCst), 1);
        }
    }
}
