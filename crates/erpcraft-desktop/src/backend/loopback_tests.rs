// SPDX-License-Identifier: AGPL-3.0-only
//! The backend through the real client, against a server on this machine the test opens. The
//! server answers a sign-in and a refresh with a session and every other request as the test's
//! script says (an answer, or the connection closed once the request is read), and notes each
//! request's method, path and headers before it answers, so every request the backend made is
//! noted by the time its outcome comes back. The runtime is a current-thread one: a spawned
//! task runs only while the test drives it, so what happens between `run` and the drive is
//! certain. The client retries nothing (`RetryPolicy::NONE`), so the server sees each attempt
//! the backend makes and no other. Expected values are written out by hand.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use erpcraft_api::{ApiError, ErrorCode, Record, SignInRequest};
use erpcraft_client::{Client, RetryPolicy};
use erpcraft_ui::{Backend, Outcome};
use erpcraft_ui_model::{
    Answer, Credentials, Effect, Failure, RecordTarget, RecordVersion, Request, RequestId,
};
use tokio::runtime::{Builder, Runtime};

use super::ClientBackend;
use super::keys::{Clock, FakeClock, WriteKeys};

const SIGN_IN: &str = "POST /api/v1/auth/sign-in";
const SIGN_OUT: &str = "POST /api/v1/auth/sign-out";
const DIRECTORY: &str = "POST /api/v1/auth/directory/sign-in";
const REFRESH: &str = "POST /api/v1/auth/refresh";
const LIST: &str = "GET /api/v1/companies";
const READ_BY_ID: &str = "GET /api/v1/companies/by-id/7";
const UPDATE_BY_ID: &str = "PATCH /api/v1/companies/by-id/7";

/// The version the record is read at, and the one it has after the update.
const VERSION: &str = "1765612345678901";
const NEXT_VERSION: &str = "1765612345678902";
/// The same two as the server sends them: strong entity tags.
const VERSION_TAG: &str = r#""1765612345678901""#;
const NEXT_VERSION_TAG: &str = r#""1765612345678902""#;

/// A session, as the server sends it for a sign-in or a refresh.
const SESSION: &str = concat!(
    r#"{"data":{"access_token":"access","access_expires_at":"2026-12-13T10:00:00Z","#,
    r#""refresh_token":"refresh","refresh_expires_at":"2026-12-20T10:00:00Z"},"#,
    r#""error":null,"meta":{"request_id":"r1","cursor":null,"has_more":null}}"#,
);

/// The refusal of an expired access token.
const EXPIRED: &str = concat!(
    r#"{"data":null,"error":{"code":"UNAUTHENTICATED","message":"The session has expired.","#,
    r#""details":[]},"meta":{"request_id":"r2","cursor":null,"has_more":null}}"#,
);

/// The company Acme Ltd, id 7.
const RECORD: &str = concat!(
    r#"{"data":{"id":7,"name":"Acme Ltd","abbr":"AC"},"#,
    r#""error":null,"meta":{"request_id":"r3","cursor":null,"has_more":null}}"#,
);

/// The refusal of a write stating a version the record no longer has.
const STALE_MESSAGE: &str = "The record has changed since it was read.";
const STALE: &str = concat!(
    r#"{"data":null,"error":{"code":"PRECONDITION_FAILED","#,
    r#""message":"The record has changed since it was read.","details":[]},"#,
    r#""meta":{"request_id":"r4","cursor":null,"has_more":null}}"#,
);

/// The directory's account goes with no user of the tenant.
const NOT_LINKED: &str = concat!(
    r#"{"data":null,"error":{"code":"FORBIDDEN","message":"Not linked.","details":[]},"#,
    r#""meta":{"request_id":"r7","cursor":null,"has_more":null}}"#,
);

/// The server failing for a moment.
const UNAVAILABLE: &str = concat!(
    r#"{"data":null,"error":{"code":"UNAVAILABLE","message":"Try again shortly.","#,
    r#""details":[]},"meta":{"request_id":"r6","cursor":null,"has_more":null}}"#,
);

/// A client policy retrying once at once: a try's `503` is tried again within the same call.
const ONE_RETRY: RetryPolicy = RetryPolicy {
    max_retries: 1,
    base_delay: Duration::ZERO,
    max_delay: Duration::ZERO,
    max_retry_after: Duration::ZERO,
    max_elapsed: Duration::from_secs(60),
};

/// The replay window's length, as the tests move the clocks by it.
const WINDOW: Duration = Duration::from_secs(25 * 60);

/// The server's rate limit.
const RATE_LIMITED_MESSAGE: &str = "Too many requests; try again shortly.";
const RATE_LIMITED: &str = concat!(
    r#"{"data":null,"error":{"code":"RATE_LIMITED","#,
    r#""message":"Too many requests; try again shortly.","details":[]},"#,
    r#""meta":{"request_id":"r5","cursor":null,"has_more":null}}"#,
);

/// What the server does with a request.
enum Reply {
    /// Answers with this status line's status, an `ETag` if given, and this body.
    Answer { status: &'static str, etag: Option<&'static str>, body: &'static str },
    /// Closes the connection without answering, once the request is read.
    Close,
}

/// The test's script: the reply to a request (its method and path), given how many requests
/// with the same method and path came before it. Sign-in and refresh are answered for it.
type Script = fn(&str, usize) -> Reply;

/// A request as the server read it.
struct Seen {
    /// Its method and path.
    target: String,
    /// Its headers, names in lower case.
    headers: Vec<(String, String)>,
}

impl Seen {
    /// The value of the header `name`.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str())
    }
}

/// Reads one request from `reader`, or `None` for a connection that sent nothing (the test's
/// signal that it is done).
fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Seen> {
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap() == 0 {
        return None;
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map_or(0, |(_, value)| value.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut parts = first.split_whitespace();
    let target = format!("{} {}", parts.next().unwrap(), parts.next().unwrap());
    Some(Seen { target, headers })
}

/// Writes `reply` to the connection, or closes it.
fn answer(reader: BufReader<TcpStream>, reply: Reply) {
    let Reply::Answer { status, etag, body } = reply else { return };
    let etag = etag.map(|tag| format!("\r\netag: {tag}")).unwrap_or_default();
    let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close");
    let text = format!("{head}{etag}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
    reader.into_inner().write_all(text.as_bytes()).unwrap();
}

/// Moves the fake clocks on by `by` when the request `target` arrives with `before` requests
/// to the same target ahead of it, before it is answered: time passing while a send is out.
struct Hook {
    clock: Arc<FakeClock>,
    target: &'static str,
    before: usize,
    by: Duration,
}

/// Serves one request per connection, as `script` says, until a connection sends nothing;
/// returns every request it read, in order.
fn serve(listener: TcpListener, script: Script) -> JoinHandle<Vec<Seen>> {
    serve_with(listener, script, None)
}

/// As [`serve`], running `hook` when its request arrives.
fn serve_with(listener: TcpListener, script: Script, hook: Option<Hook>) -> JoinHandle<Vec<Seen>> {
    thread::spawn(move || {
        let mut seen: Vec<Seen> = Vec::new();
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let Some(request) = read_request(&mut reader) else { break };
            let before = seen.iter().filter(|earlier| earlier.target == request.target).count();
            if let Some(hook) = &hook
                && hook.target == request.target
                && hook.before == before
            {
                hook.clock.advance(hook.by);
            }
            let reply = if request.target == SIGN_IN || request.target == REFRESH {
                Reply::Answer { status: "200 OK", etag: None, body: SESSION }
            } else {
                script(&request.target, before)
            };
            seen.push(request);
            answer(reader, reply);
        }
        seen
    })
}

/// Ends the server at `address` and gives the requests it read.
fn stop(address: SocketAddr, server: JoinHandle<Vec<Seen>>) -> Vec<Seen> {
    drop(TcpStream::connect(address).unwrap());
    server.join().unwrap()
}

/// A backend signed in to a server on this machine that follows `script`.
struct Harness {
    runtime: Runtime,
    client: Client,
    backend: ClientBackend,
    address: SocketAddr,
    server: JoinHandle<Vec<Seen>>,
}

/// How a harness is set up.
struct Setup {
    /// What the server answers.
    script: Script,
    /// Where the backend keeps its write keys (and on which clocks).
    keys: WriteKeys,
    /// What the server does to the clocks while a request is out.
    hook: Option<Hook>,
    /// The client's retries within one call.
    policy: RetryPolicy,
}

impl Setup {
    /// A server following `script`, the system's clocks, and no retries in the client.
    fn new(script: Script) -> Self {
        Self { script, keys: WriteKeys::default(), hook: None, policy: RetryPolicy::NONE }
    }

    /// The same, with the backend's keys on `clock` and `hook` run by the server.
    fn on_clock(script: Script, clock: &Arc<FakeClock>, hook: Option<Hook>) -> Self {
        let keys = WriteKeys::with_clock(Arc::clone(clock) as Arc<dyn Clock>);
        Self { keys, hook, ..Self::new(script) }
    }
}

impl Harness {
    /// Starts the server and signs in through the backend.
    fn signed_in(script: Script) -> Self {
        Self::start(Setup::new(script))
    }

    /// Starts the server as `setup` says and signs in through the backend.
    fn start(setup: Setup) -> Self {
        let Setup { script, keys, hook, policy } = setup;
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = {
            let _entered = runtime.enter();
            Client::new(&format!("http://{address}")).unwrap().with_retry_policy(policy)
        };
        let backend = ClientBackend::with_keys(client.clone(), runtime.handle().clone(), keys);
        let server = serve_with(listener, script, hook);
        let harness = Self { runtime, client, backend, address, server };
        let signed_in = harness.run(first_attempt(1, Request::SignIn(credentials())));
        assert_eq!(signed_in, Ok(Answer::SignedIn));
        harness
    }

    /// Runs `effect` to its outcome.
    fn run(&self, effect: Effect) -> Outcome {
        self.runtime.block_on(self.backend.run(effect))
    }

    /// Ends the server and gives the requests it read.
    fn requests(self) -> Vec<Seen> {
        stop(self.address, self.server)
    }
}

fn credentials() -> Credentials {
    Credentials {
        tenant: "acme".to_owned(),
        email: "ana@acme.test".to_owned(),
        password: "secret".to_owned(),
        code: None,
    }
}

fn first_attempt(id: u64, request: Request) -> Effect {
    Effect { id: RequestId(id), request, retry_of: None }
}

/// The company the server sends, as a record.
fn acme() -> Record {
    Record::from_iter([
        ("id".to_owned(), 7.into()),
        ("name".to_owned(), "Acme Ltd".into()),
        ("abbr".to_owned(), "AC".into()),
    ])
}

/// Company 7's abbreviation changed to `AC`, at `VERSION`.
fn update() -> Request {
    Request::Update {
        path: "companies".to_owned(),
        record: RecordTarget::Id(7),
        changes: Record::from_iter([("abbr".to_owned(), "AC".into())]),
        expect: RecordVersion::new(VERSION),
    }
}

/// The targets of `seen`, in order.
fn targets(seen: &[Seen]) -> Vec<&str> {
    seen.iter().map(|request| request.target.as_str()).collect()
}

#[test]
fn a_read_gives_the_records_etag_as_its_version() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: Some(VERSION_TAG),
        body: RECORD,
    });
    let read = Request::Read { path: "companies".to_owned(), record: RecordTarget::Id(7) };
    let outcome = harness.run(first_attempt(2, read));
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(VERSION) };
    assert_eq!(outcome, Ok(expected));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, READ_BY_ID]);
}

#[test]
fn an_update_goes_by_id_and_states_the_version_it_read() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "200 OK",
        etag: Some(NEXT_VERSION_TAG),
        body: RECORD,
    });
    let outcome = harness.run(first_attempt(2, update()));
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(NEXT_VERSION) };
    assert_eq!(outcome, Ok(expected));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, UPDATE_BY_ID]);
    assert_eq!(seen[1].header("if-match"), Some(VERSION_TAG));
    assert!(seen[1].header("idempotency-key").is_some_and(|key| !key.is_empty()));
}

#[test]
fn a_write_on_an_old_version_is_refused_as_precondition_failed() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "412 Precondition Failed",
        etag: None,
        body: STALE,
    });
    let outcome = harness.run(first_attempt(2, update()));
    let refusal = ApiError::new(ErrorCode::PreconditionFailed, STALE_MESSAGE);
    assert_eq!(outcome, Err(Failure::Refused(refusal)));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, UPDATE_BY_ID]);
}

#[test]
fn a_write_whose_answer_was_lost_is_not_known_and_its_retry_sends_the_same_key() {
    // The first update is read and its connection closed unanswered; the retry is answered.
    let harness = Harness::signed_in(|_, before| match before {
        0 => Reply::Close,
        _ => Reply::Answer { status: "200 OK", etag: Some(NEXT_VERSION_TAG), body: RECORD },
    });
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::OutcomeUnknown));
    let retry = Effect { id: RequestId(3), request: update(), retry_of: Some(RequestId(2)) };
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(NEXT_VERSION) };
    assert_eq!(harness.run(retry), Ok(expected));
    let seen = harness.requests();
    assert_eq!(targets(&seen), [SIGN_IN, UPDATE_BY_ID, UPDATE_BY_ID]);
    let first_key = seen[1].header("idempotency-key");
    assert!(first_key.is_some_and(|key| !key.is_empty()));
    assert_eq!(seen[2].header("idempotency-key"), first_key);
}

#[test]
fn a_write_the_server_never_took_the_connection_for_is_unreachable() {
    let Harness { runtime, backend, address, server, .. } =
        Harness::signed_in(|_, _| Reply::Answer { status: "200 OK", etag: None, body: RECORD });
    // The server stops and its port closes: the write's connection is refused.
    assert_eq!(targets(&stop(address, server)), [SIGN_IN]);
    let create = Request::Create { path: "companies".to_owned(), body: acme() };
    let outcome = runtime.block_on(backend.run(first_attempt(2, create)));
    assert_eq!(outcome, Err(Failure::Unreachable));
}

#[test]
fn a_request_asked_for_before_a_new_sign_in_sends_nothing_under_it() {
    let harness =
        Harness::signed_in(|_, _| Reply::Answer { status: "200 OK", etag: None, body: RECORD });
    let list = Request::List { path: "companies".to_owned(), cursor: None };
    // Bound to the first session now; its task has not run, since nothing drove the runtime.
    let pending = harness.backend.run(first_attempt(2, list));
    // A new sign-in completes through a clone of the client, on another runtime.
    let other = Builder::new_current_thread().enable_all().build().unwrap();
    let body = SignInRequest {
        tenant: "globex".to_owned(),
        email: "hank@globex.test".to_owned(),
        password: "secret".to_owned(),
        code: None,
    };
    other.block_on(harness.client.sign_in(body)).unwrap();
    assert_eq!(harness.runtime.block_on(pending), Err(Failure::SignedOut));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, SIGN_IN]);
}

#[test]
fn a_request_refused_with_an_expired_token_is_refreshed_and_sent_again() {
    let harness = Harness::signed_in(|_, _| Reply::Answer {
        status: "401 Unauthorized",
        etag: None,
        body: EXPIRED,
    });
    let list = Request::List { path: "companies".to_owned(), cursor: None };
    // Refused again after the refresh: the session is over.
    assert_eq!(harness.run(first_attempt(2, list)), Err(Failure::SignedOut));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, LIST, REFRESH, LIST]);
}

/// A retry of write 2 (the first attempt of [`update`]) as effect `id`.
fn retry_of_two(id: u64) -> Effect {
    Effect { id: RequestId(id), request: update(), retry_of: Some(RequestId(2)) }
}

/// The idempotency keys of the updates in `seen`, in order.
fn update_keys(seen: &[Seen]) -> Vec<Option<&str>> {
    let updates = seen.iter().filter(|request| request.target == UPDATE_BY_ID);
    updates.map(|request| request.header("idempotency-key")).collect()
}

#[test]
fn a_rate_limited_retry_keeps_the_first_attempts_key() {
    // Lost, then rate limited, then answered.
    let harness = Harness::signed_in(|_, before| match before {
        0 => Reply::Close,
        1 => Reply::Answer { status: "429 Too Many Requests", etag: None, body: RATE_LIMITED },
        _ => Reply::Answer { status: "200 OK", etag: Some(NEXT_VERSION_TAG), body: RECORD },
    });
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::OutcomeUnknown));
    let limited = ApiError::new(ErrorCode::RateLimited, RATE_LIMITED_MESSAGE);
    assert_eq!(harness.run(retry_of_two(3)), Err(Failure::Refused(limited)));
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(NEXT_VERSION) };
    assert_eq!(harness.run(retry_of_two(4)), Ok(expected));
    let seen = harness.requests();
    let keys = update_keys(&seen);
    assert_eq!(keys.len(), 3);
    assert!(keys[0].is_some_and(|key| !key.is_empty()));
    assert_eq!(keys[1], keys[0]);
    assert_eq!(keys[2], keys[0]);
}

#[test]
fn a_retry_whose_connection_was_refused_keeps_the_key_for_the_next() {
    let Harness { runtime, backend, address, server, .. } = Harness::signed_in(|_, _| Reply::Close);
    assert_eq!(
        runtime.block_on(backend.run(first_attempt(2, update()))),
        Err(Failure::OutcomeUnknown)
    );
    let before = stop(address, server);
    // The server is down: the retry's connection is refused, and nothing was sent.
    assert_eq!(runtime.block_on(backend.run(retry_of_two(3))), Err(Failure::Unreachable));
    // The server is back on the same address and answers this time.
    let back = serve(TcpListener::bind(address).unwrap(), |_, _| Reply::Answer {
        status: "200 OK",
        etag: Some(NEXT_VERSION_TAG),
        body: RECORD,
    });
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(NEXT_VERSION) };
    assert_eq!(runtime.block_on(backend.run(retry_of_two(4))), Ok(expected));
    let after = stop(address, back);
    assert_eq!(targets(&before), [SIGN_IN, UPDATE_BY_ID]);
    assert_eq!(targets(&after), [UPDATE_BY_ID]);
    let first_key = update_keys(&before)[0];
    assert!(first_key.is_some_and(|key| !key.is_empty()));
    assert_eq!(update_keys(&after)[0], first_key);
}

#[test]
fn a_retry_past_the_replay_window_cannot_be_made_and_sends_nothing() {
    let clock = FakeClock::new();
    let harness = Harness::start(Setup::on_clock(|_, _| Reply::Close, &clock, None));
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::OutcomeUnknown));
    clock.advance(Duration::from_secs(25 * 60));
    assert_eq!(harness.run(retry_of_two(3)), Err(Failure::CannotRetry));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, UPDATE_BY_ID]);
}

#[test]
fn a_retry_of_a_write_whose_key_is_not_kept_cannot_be_made_and_sends_nothing() {
    let harness = Harness::signed_in(|_, _| Reply::Close);
    // Write 2 was never sent through this backend, so it has no key.
    assert_eq!(harness.run(retry_of_two(3)), Err(Failure::CannotRetry));
    assert_eq!(targets(&harness.requests()), [SIGN_IN]);
}

#[test]
fn a_write_refused_for_its_token_after_a_try_that_may_have_applied_is_not_refreshed() {
    // Within one call the client tries again after the 503 and gets a 401: the first try may
    // have applied the update. Then the retry is answered.
    let script: Script = |_, before| match before {
        0 => Reply::Answer { status: "503 Service Unavailable", etag: None, body: UNAVAILABLE },
        1 => Reply::Answer { status: "401 Unauthorized", etag: None, body: EXPIRED },
        _ => Reply::Answer { status: "200 OK", etag: Some(NEXT_VERSION_TAG), body: RECORD },
    };
    let harness = Harness::start(Setup { policy: ONE_RETRY, ..Setup::new(script) });
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::OutcomeUnknown));
    let expected = Answer::Record { record: acme(), version: RecordVersion::new(NEXT_VERSION) };
    assert_eq!(harness.run(retry_of_two(3)), Ok(expected));
    let seen = harness.requests();
    // No refresh: the first call's 401 came after a try that may have applied.
    assert_eq!(targets(&seen), [SIGN_IN, UPDATE_BY_ID, UPDATE_BY_ID, UPDATE_BY_ID]);
    let keys = update_keys(&seen);
    assert!(keys[0].is_some_and(|key| !key.is_empty()));
    assert_eq!(keys[1], keys[0]);
    assert_eq!(keys[2], keys[0]);
}

#[test]
fn a_first_attempts_key_that_passes_the_window_during_its_send_is_not_sent_again() {
    // The first update is out for 25 minutes (a suspension) and refused for its token; after
    // the refresh its key is too old, and the update is not sent again.
    let clock = FakeClock::new();
    let hook = Hook { clock: Arc::clone(&clock), target: UPDATE_BY_ID, before: 0, by: WINDOW };
    let script: Script =
        |_, _| Reply::Answer { status: "401 Unauthorized", etag: None, body: EXPIRED };
    let harness = Harness::start(Setup::on_clock(script, &clock, Some(hook)));
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::Unreachable));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, UPDATE_BY_ID, REFRESH]);
}

#[test]
fn a_retrys_key_that_passes_the_window_during_its_send_is_not_sent_again() {
    // The first update's answer is lost; the retry is out for 25 minutes and refused for its
    // token; after the refresh its key is too old.
    let clock = FakeClock::new();
    let hook = Hook { clock: Arc::clone(&clock), target: UPDATE_BY_ID, before: 1, by: WINDOW };
    let script: Script = |_, before| match before {
        0 => Reply::Close,
        _ => Reply::Answer { status: "401 Unauthorized", etag: None, body: EXPIRED },
    };
    let harness = Harness::start(Setup::on_clock(script, &clock, Some(hook)));
    assert_eq!(harness.run(first_attempt(2, update())), Err(Failure::OutcomeUnknown));
    assert_eq!(harness.run(retry_of_two(3)), Err(Failure::CannotRetry));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, UPDATE_BY_ID, UPDATE_BY_ID, REFRESH]);
}

#[test]
fn a_write_submitted_before_a_sign_out_is_not_sent_after_it() {
    let harness =
        Harness::signed_in(|_, _| Reply::Answer { status: "200 OK", etag: None, body: RECORD });
    let create = Request::Create { path: "companies".to_owned(), body: acme() };
    // Neither task has run: nothing drove the runtime. The create's runs first.
    let created = harness.backend.run(first_attempt(2, create));
    let ended = harness.backend.run(first_attempt(3, Request::SignOut));
    let outcomes = harness.runtime.block_on(async { (created.await, ended.await) });
    assert_eq!(outcomes, (Err(Failure::SignedOut), Ok(Answer::SessionEnded { revoked: true })));
    assert_eq!(targets(&harness.requests()), [SIGN_IN, SIGN_OUT]);
}

#[test]
fn a_directory_sign_in_starts_a_session_and_its_refusal_keeps_its_code() {
    let harness = Harness::signed_in(|target, before| match (target, before) {
        (DIRECTORY, 0) => Reply::Answer { status: "200 OK", etag: None, body: SESSION },
        (DIRECTORY, _) => Reply::Answer { status: "403 Forbidden", etag: None, body: NOT_LINKED },
        _ => Reply::Answer { status: "200 OK", etag: None, body: RECORD },
    });
    let list = Request::List { path: "companies".to_owned(), cursor: None };
    // Asked under the first session; the directory's sign-in replaces it before it is sent.
    let pending = harness.backend.run(first_attempt(2, list));
    let signed_in = harness.run(first_attempt(3, Request::DirectorySignIn(credentials())));
    assert_eq!(signed_in, Ok(Answer::SignedIn));
    assert_eq!(harness.runtime.block_on(pending), Err(Failure::SignedOut));
    let refused = harness.run(first_attempt(4, Request::DirectorySignIn(credentials())));
    let Err(Failure::Refused(error)) = refused else { panic!("{refused:?}") };
    assert_eq!(error.code, ErrorCode::Forbidden);
    assert_eq!(targets(&harness.requests()), [SIGN_IN, DIRECTORY, DIRECTORY]);
}
