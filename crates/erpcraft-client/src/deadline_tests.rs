// SPDX-License-Identifier: AGPL-3.0-only
//! The retry deadline through the transport, against a server on this machine that answers
//! every try `503`. The time the call has taken comes from a set [`Elapsed`], never from a
//! clock, and the waits between tries are zero. Some answers' bodies stall or are cut short, to
//! show that a retry never waits on a body and what a held answer whose body is lost or never
//! comes gives (the wait for it set to zero, so no test depends on how long anything takes).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::*;
use crate::key::IdempotencyKey;

/// The deadline the tests' policy sets.
const DEADLINE: Duration = Duration::from_secs(1);

/// Tries after the first that the tests' policy allows.
const RETRIES: u32 = 3;

/// How long one try may take in the tests: so long that a call which waited on a stalled body
/// would never come back within a test run.
const TRY_TIMEOUT: Duration = Duration::from_secs(3600);

/// When a test gives up on a call that hangs. Not a measurement: a call that waits on no body
/// needs no time to speak of, and one that does would wait for [`TRY_TIMEOUT`].
const HANG_GUARD: Duration = Duration::from_secs(60);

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

impl Advancing {
    /// At the deadline when the first answer comes (a zero wait may start then), past it once
    /// the wait is over.
    fn past_after_the_wait() -> Self {
        let later = DEADLINE.saturating_add(Duration::from_millis(1));
        Self { reads: AtomicUsize::new(0), first: DEADLINE, later }
    }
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

/// What the server does with a `503`'s body.
#[derive(Clone, Copy)]
enum Body {
    /// None, and says so (`content-length: 0`).
    Whole,
    /// Announces 64 bytes, sends none and closes the connection.
    CutShort,
    /// Announces 64 bytes, sends none and keeps the connection open.
    Stalled,
}

/// The `503` head announcing a body of `length` bytes.
fn head(length: usize) -> String {
    let status = "HTTP/1.1 503 Service Unavailable";
    format!("{status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n")
}

/// Reads one request's head from `stream`, answers it as `body` says, and gives the stream back
/// if it must stay open.
fn answer(stream: TcpStream, body: Body) -> Option<TcpStream> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
        line.clear();
    }
    let announced = if matches!(body, Body::Whole) { 0 } else { 64 };
    reader.get_mut().write_all(head(announced).as_bytes()).unwrap();
    matches!(body, Body::Stalled).then(|| reader.into_inner())
}

/// A server answering every request `503` with no `Retry-After`, the body of try number `n`
/// (0 for the first) as `plan(n)` says, and the count of the requests it read (counted before
/// it answers). It runs until the test binary ends.
fn unavailable(plan: fn(usize) -> Body) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&tries);
    thread::spawn(move || {
        let mut open = Vec::new();
        for stream in listener.incoming() {
            let try_number = counted.fetch_add(1, Ordering::SeqCst);
            open.extend(answer(stream.unwrap(), plan(try_number)));
        }
    });
    (base, tries)
}

/// [`unavailable`] with every body whole.
fn always_unavailable() -> (String, Arc<AtomicUsize>) {
    unavailable(|_| Body::Whole)
}

fn transport() -> Transport {
    waiting_for_held_bodies(HELD_BODY_WAIT)
}

/// [`transport`], waiting at most `wait` for a held answer's body.
fn waiting_for_held_bodies(wait: Duration) -> Transport {
    let policy = RetryPolicy {
        max_retries: RETRIES,
        base_delay: Duration::ZERO,
        max_delay: Duration::ZERO,
        max_retry_after: Duration::ZERO,
        max_elapsed: DEADLINE,
    };
    Transport {
        http: reqwest::Client::new(),
        policy,
        timeout: TRY_TIMEOUT,
        max_body: DEFAULT_MAX_BODY,
        max_success_body: None,
        held_body_wait: wait,
    }
}

/// A read of the companies at `base`, sent with `key` (a read may carry one), which may be sent
/// again whatever came of a try.
fn read_companies(base: &str, key: Option<IdempotencyKey>) -> Prepared {
    let call = crate::wire::Call {
        method: reqwest::Method::GET,
        url: format!("{base}/api/v1/companies"),
        signature: crate::wire::Signature::Anonymous,
        body: None,
        precondition: None,
    };
    crate::wire::prepare(call, key)
}

#[tokio::test(flavor = "current_thread")]
async fn no_retry_starts_once_the_deadline_has_passed() {
    let (base, tries) = always_unavailable();
    let past = Took(DEADLINE.saturating_add(Duration::from_millis(1)));
    let answer = transport().send_timed(&read_companies(&base, None), &past).await.unwrap();
    assert_eq!(answer.status, 503);
    assert_eq!(tries.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn every_retry_starting_by_the_deadline_is_sent() {
    let (base, tries) = always_unavailable();
    let at = Took(DEADLINE);
    let answer = transport().send_timed(&read_companies(&base, None), &at).await.unwrap();
    assert_eq!(answer.status, 503);
    let all = usize::try_from(RETRIES).unwrap().saturating_add(1);
    assert_eq!(tries.load(Ordering::SeqCst), all);
}

#[tokio::test(flavor = "current_thread")]
async fn a_retry_whose_wait_ends_past_the_deadline_returns_the_answer_before_it() {
    let (base, tries) = always_unavailable();
    let late = Advancing::past_after_the_wait();
    let answer = transport().send_timed(&read_companies(&base, None), &late).await.unwrap();
    assert_eq!(answer.status, 503);
    assert_eq!(tries.load(Ordering::SeqCst), 1);
    assert_eq!(late.reads.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn with_no_measure_of_time_only_the_first_try_is_sent() {
    let (base, tries) = always_unavailable();
    let answer = transport().send_timed(&read_companies(&base, None), &Unmeasured).await;
    assert_eq!(answer.unwrap().status, 503);
    assert_eq!(tries.load(Ordering::SeqCst), 1);
}

/// Every answer's body stalls but the last one's, which the policy sends no retry after.
fn stalls_but_the_last(try_number: usize) -> Body {
    if try_number < usize::try_from(RETRIES).unwrap() { Body::Stalled } else { Body::Whole }
}

#[tokio::test(flavor = "current_thread")]
async fn a_retry_never_waits_on_the_answers_body() {
    // Only the last answer's body is read; a stalled one read first would hold the call for
    // the try's timeout, an hour, which the guard reports as a hang.
    let last = usize::try_from(RETRIES).unwrap();
    let (base, tries) = unavailable(stalls_but_the_last);
    let prepared = read_companies(&base, None);
    let (transport, took) = (transport(), Took(Duration::ZERO));
    let call = transport.send_timed(&prepared, &took);
    let answer = tokio::time::timeout(HANG_GUARD, call).await.expect("no try waited on a body");
    assert_eq!(answer.unwrap().status, 503);
    assert_eq!(tries.load(Ordering::SeqCst), last.saturating_add(1));
}

#[tokio::test(flavor = "current_thread")]
async fn a_held_answer_whose_body_is_lost_gives_its_status_and_key() {
    let (base, tries) = unavailable(|_| Body::CutShort);
    let key = IdempotencyKey::parse("k-held").unwrap();
    let prepared = read_companies(&base, Some(key.clone()));
    let late = Advancing::past_after_the_wait();
    let error = transport().send_timed(&prepared, &late).await.unwrap_err();
    let failed = matches!(
        error,
        ClientError::BodyUnread { status: 503, source: UnreadCause::Failed(_), .. }
    );
    assert!(failed, "{error:?}");
    assert_eq!(error.status(), Some(503));
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(tries.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_held_answer_whose_body_stalls_gives_its_status_and_key_once_the_wait_is_over() {
    // The held body is waited for not at all: a body that never comes is given up on the first
    // time the read is found pending and the timer up, never after the try's timeout (an hour,
    // which the guard reports as a hang).
    let (base, tries) = unavailable(|_| Body::Stalled);
    let key = IdempotencyKey::parse("k-stalled").unwrap();
    let prepared = read_companies(&base, Some(key.clone()));
    let transport = waiting_for_held_bodies(Duration::ZERO);
    let late = Advancing::past_after_the_wait();
    let call = transport.send_timed(&prepared, &late);
    let result = tokio::time::timeout(HANG_GUARD, call).await.expect("no wait for the held body");
    let error = result.unwrap_err();
    let timed_out = matches!(
        error,
        ClientError::BodyUnread { status: 503, source: UnreadCause::TimedOut(Duration::ZERO), .. }
    );
    assert!(timed_out, "{error:?}");
    assert_eq!(error.idempotency_key(), Some(&key));
    assert_eq!(tries.load(Ordering::SeqCst), 1);
}
