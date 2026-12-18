// SPDX-License-Identifier: AGPL-3.0-only
//! A sign-in through the provider, whole, against a server on this machine the test opens and
//! a browser that opens nothing. The server answers the start with a page whose query carries
//! the port and the state the client sent, so the fake browser knows where to come back; it
//! answers the exchange with a session (holding it back while a test says so), a password
//! sign-in with another, and a sign-out with nothing. The fake browser plays its script against
//! the client's listener from a thread of its own, as a real browser would, and hands back the
//! answers it read. The runtime is a current-thread one, so the backend's tasks run only while
//! the test waits on something. No wall-clock timing: a limit a test needs to pass is zero, and
//! one it must never reach is only there so that a fault fails the test instead of hanging it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use erpcraft_api::{ProviderSignInError, code_challenge};
use erpcraft_client::{Client, RetryPolicy};
use erpcraft_ui::{Backend, Outcome, PendingOutcome};
use erpcraft_ui_model::{
    Answer, Credentials, Effect, Failure, Request, RequestId, SignInMethods, SignInProvider,
    SignInProviderKind,
};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;

use super::ClientBackend;
use super::browser::Browser;
use super::provider::ProviderSettings;
use super::race::{Either, race};

const START: &str = "POST /api/v1/auth/provider/start";
const FINISH: &str = "POST /api/v1/auth/provider/finish";
const METHODS: &str = "POST /api/v1/auth/methods";
const SIGN_IN: &str = "POST /api/v1/auth/sign-in";
const DIRECTORY: &str = "POST /api/v1/auth/directory/sign-in";
const SIGN_OUT: &str = "POST /api/v1/auth/sign-out";

/// The provider's page the server names, before the query it adds.
const PROVIDER_PAGE: &str = "https://login.example/authorize";
/// The one-time code the fake browser brings back.
const CODE: &str = "one-time-code";
/// A state of the right shape that is not the sign-in's.
const OTHER_STATE: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// The success envelope around `data`.
fn envelope(data: &str) -> String {
    format!(
        r#"{{"data":{data},"error":null,"meta":{{"request_id":"r1","cursor":null,"has_more":null}}}}"#
    )
}

/// A session whose access token is `access`.
fn session(access: &str) -> String {
    envelope(&format!(
        r#"{{"access_token":"{access}","access_expires_at":"2026-12-15T10:00:00Z","refresh_token":"refresh-{access}","refresh_expires_at":"2026-12-22T10:00:00Z"}}"#
    ))
}

/// The value of the JSON field `name` in `body`, a string or a number, as text.
fn json_field(body: &str, name: &str) -> String {
    let (_, rest) = body.split_once(&format!("\"{name}\":")).unwrap();
    let rest = rest.trim_start_matches('"');
    rest.split(['"', ',', '}']).next().unwrap().to_owned()
}

/// A request as the server read it.
struct Seen {
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str())
    }
}

/// Reads one request, or `None` for a connection that sent nothing (the test is done).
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
    Some(Seen { target, headers, body: String::from_utf8(body).unwrap() })
}

/// Holds the exchange's answer back: says when it arrived, answers once told to.
struct Gate {
    arrived: oneshot::Sender<()>,
    go: mpsc::Receiver<()>,
}

/// What the server answers `request`, the status line's status and the body.
fn reply(request: &Seen, provider_page: &str, gate: &mut Option<Gate>) -> (&'static str, String) {
    match request.target.as_str() {
        START => {
            let port = json_field(&request.body, "port");
            let state = json_field(&request.body, "state");
            let page = format!("{provider_page}?port={port}&state={state}");
            let started =
                format!(r#"{{"authorization_url":"{page}","expires_at":"2026-12-15T10:05:00Z"}}"#);
            ("200 OK", envelope(&started))
        }
        FINISH => {
            if let Some(Gate { arrived, go }) = gate.take() {
                arrived.send(()).unwrap();
                go.recv().unwrap();
            }
            ("200 OK", session("provider-access"))
        }
        METHODS => ("200 OK", envelope(r#"{"password":false,"provider":{"label":"Contoso"}}"#)),
        SIGN_IN => ("200 OK", session("password-access")),
        DIRECTORY => ("200 OK", session("directory-access")),
        SIGN_OUT => ("204 No Content", String::new()),
        _ => ("404 Not Found", String::new()),
    }
}

/// Serves one request per connection until a connection sends nothing; gives what it read.
fn serve(
    listener: TcpListener,
    provider_page: &'static str,
    mut gate: Option<Gate>,
) -> JoinHandle<Vec<Seen>> {
    thread::spawn(move || {
        let mut seen = Vec::new();
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let Some(request) = read_request(&mut reader) else { break };
            let (status, body) = reply(&request, provider_page, &mut gate);
            seen.push(request);
            let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json");
            let text = format!(
                "{head}\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
            reader.into_inner().write_all(text.as_bytes()).unwrap();
        }
        seen
    })
}

/// What the fake browser does once opened: given the listener's port and the state, the
/// answers it read.
type Script = fn(u16, &str) -> Vec<String>;

/// A browser that opens nothing: it notes the page, plays its script against the client's
/// listener from a thread of its own, and hands the answers back.
struct FakeBrowser {
    opened: Mutex<Vec<String>>,
    script: Script,
    browsed: Mutex<Option<oneshot::Sender<Vec<String>>>>,
}

impl Browser for FakeBrowser {
    fn open(&self, page: &str) -> std::io::Result<()> {
        self.opened.lock().unwrap().push(page.to_owned());
        let url = url::Url::parse(page).unwrap();
        let query = |name: &str| {
            url.query_pairs().find(|(own, _)| own == name).map(|(_, value)| value.into_owned())
        };
        let port: u16 = query("port").unwrap().parse().unwrap();
        let state = query("state").unwrap();
        let script = self.script;
        let browsed = self.browsed.lock().unwrap().take();
        thread::spawn(move || {
            let answers = script(port, &state);
            if let Some(browsed) = browsed {
                // The test may have stopped waiting; nothing to tell then.
                drop(browsed.send(answers));
            }
        });
        Ok(())
    }
}

/// A `GET` of `target` from the client's listener, as a browser sends it.
fn get(target: &str) -> String {
    format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/html\r\n\r\n")
}

/// Sends `request` to the listener on `port` and reads the answer to the end; `refused` when
/// nothing listens.
fn visit(port: u16, request: &str) -> String {
    let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else {
        return "refused".to_owned();
    };
    let mut answer = String::new();
    if stream.write_all(request.as_bytes()).is_ok() {
        // A connection reset part way leaves what arrived.
        drop(stream.read_to_string(&mut answer));
    }
    answer
}

/// The sign-in's own answer, carrying `CODE`.
fn come_back(port: u16, state: &str) -> String {
    visit(port, &get(&format!("/signed-in?state={state}&code={CODE}")))
}

/// How a harness is set up.
struct Setup {
    script: Script,
    provider_page: &'static str,
    gate: Option<Gate>,
    timeout: Duration,
    request_time: Duration,
}

impl Setup {
    fn new(script: Script) -> Self {
        Self {
            script,
            provider_page: PROVIDER_PAGE,
            gate: None,
            timeout: Duration::from_secs(60),
            request_time: Duration::from_secs(10),
        }
    }
}

/// A backend on a server on this machine, with a fake browser.
struct Harness {
    runtime: Runtime,
    client: Client,
    backend: ClientBackend,
    address: SocketAddr,
    server: JoinHandle<Vec<Seen>>,
    browser: Arc<FakeBrowser>,
    browsed: Option<oneshot::Receiver<Vec<String>>>,
}

impl Harness {
    fn start(setup: Setup) -> Self {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = {
            let _entered = runtime.enter();
            let base = format!("http://{address}");
            Client::new(&base).unwrap().with_retry_policy(RetryPolicy::NONE)
        };
        let (sender, browsed) = oneshot::channel();
        let browser = Arc::new(FakeBrowser {
            opened: Mutex::default(),
            script: setup.script,
            browsed: Mutex::new(Some(sender)),
        });
        let settings = ProviderSettings {
            timeout: setup.timeout,
            request_time: setup.request_time,
            browser: Arc::clone(&browser) as Arc<dyn Browser>,
        };
        let handle = runtime.handle().clone();
        let backend = ClientBackend::with_provider_settings(client.clone(), handle, settings);
        let server = serve(listener, setup.provider_page, setup.gate);
        Self { runtime, client, backend, address, server, browser, browsed: Some(browsed) }
    }

    fn submit(&self, effect: Effect) -> PendingOutcome {
        self.backend.run(effect)
    }

    fn wait(&self, pending: PendingOutcome) -> Outcome {
        self.runtime.block_on(pending)
    }

    fn run(&self, effect: Effect) -> Outcome {
        self.wait(self.submit(effect))
    }

    /// Drives the backend until the browser's script is over; gives the answers it read.
    fn browsed(&mut self) -> Vec<String> {
        let browsed = self.browsed.take().unwrap();
        self.runtime.block_on(browsed).unwrap()
    }

    fn opened(&self) -> Vec<String> {
        self.browser.opened.lock().unwrap().clone()
    }

    /// Ends the server and gives the requests it read.
    fn requests(self) -> Vec<Seen> {
        drop(TcpStream::connect(self.address).unwrap());
        self.server.join().unwrap()
    }
}

fn effect(id: u64, request: Request) -> Effect {
    Effect { id: RequestId(id), request, retry_of: None }
}

fn provider_sign_in(id: u64) -> Effect {
    effect(id, Request::ProviderSignIn { tenant: "acme".to_owned() })
}

fn cancel(id: u64, sign_in: u64) -> Effect {
    effect(id, Request::CancelProviderSignIn { sign_in: RequestId(sign_in) })
}

fn targets(seen: &[Seen]) -> Vec<&str> {
    seen.iter().map(|request| request.target.as_str()).collect()
}

/// The port of the listener the page opened in the fake browser named.
fn port_of(page: &str) -> u16 {
    let url = url::Url::parse(page).unwrap();
    let port = url.query_pairs().find(|(name, _)| name == "port").unwrap().1;
    port.parse().unwrap()
}

#[test]
fn a_sign_in_through_the_provider_goes_through_the_browser_and_exchanges_the_code() {
    let mut harness = Harness::start(Setup::new(|port, state| vec![come_back(port, state)]));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    assert!(harness.client.is_signed_in());
    let answers = harness.browsed();
    let page = &answers[0];
    assert!(page.starts_with("HTTP/1.1 200 OK\r\n"), "{page}");
    assert!(page.contains("You can close this window"), "{page}");
    for header in [
        "Content-Security-Policy: default-src 'none'",
        "Cache-Control: no-store",
        "Referrer-Policy: no-referrer",
    ] {
        assert!(page.contains(header), "{page}");
    }
    let opened = harness.opened();
    assert_eq!(opened.len(), 1);
    assert!(opened[0].starts_with("https://login.example/authorize?port="), "{opened:?}");
    let seen = harness.requests();
    assert_eq!(targets(&seen), [START, FINISH]);
    let state = json_field(&seen[0].body, "state");
    assert!(!page.contains(&state) && !page.contains(CODE), "nothing of the request is shown");
    assert_eq!(json_field(&seen[1].body, "code"), CODE);
    assert_eq!(json_field(&seen[1].body, "tenant"), "acme");
    let verifier = json_field(&seen[1].body, "code_verifier");
    assert_eq!(code_challenge(&verifier), json_field(&seen[0].body, "code_challenge"));
    assert!(seen.iter().all(|request| request.header("authorization").is_none()));
}

#[test]
fn a_wrong_state_another_path_and_another_method_do_not_end_the_wait() {
    let mut harness = Harness::start(Setup::new(|port, state| {
        vec![
            visit(port, &get(&format!("/signed-in?state={OTHER_STATE}&code=forged"))),
            visit(port, &get("/favicon.ico")),
            visit(port, &format!("POST /signed-in?state={state}&code=x HTTP/1.1\r\n\r\n")),
            visit(port, &get(&format!("/signed-in?code={CODE}"))),
            come_back(port, state),
        ]
    }));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    let answers = harness.browsed();
    let statuses: Vec<&str> = answers.iter().map(|answer| &answer[..12]).collect();
    assert_eq!(
        statuses,
        ["HTTP/1.1 400", "HTTP/1.1 404", "HTTP/1.1 405", "HTTP/1.1 400", "HTTP/1.1 200"]
    );
    let seen = harness.requests();
    assert_eq!(targets(&seen), [START, FINISH]);
    assert_eq!(json_field(&seen[1].body, "code"), CODE, "never the forged one");
}

#[test]
fn a_second_request_after_the_answer_finds_no_listener() {
    let mut harness = Harness::start(Setup::new(|port, state| {
        let first = come_back(port, state);
        vec![first, come_back(port, state)]
    }));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    let answers = harness.browsed();
    assert!(answers[0].starts_with("HTTP/1.1 200 OK"));
    // Refused, or reset by the closing listener before anything was answered.
    assert!(!answers[1].contains("HTTP/1.1"), "{}", answers[1]);
    assert_eq!(targets(&harness.requests()), [START, FINISH]);
}

#[test]
fn a_slow_connection_does_not_hold_up_the_answer() {
    // The slow request outlasts the sign-in: answered one after the other, the sign-in expires.
    let request_time = Duration::from_secs(600);
    let timeout = Duration::from_secs(20);
    let setup = Setup::new(|port, state| {
        // Half a request, and the connection kept open while the real answer comes.
        let mut slow = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        slow.write_all(b"GET /signed-in?sta").unwrap();
        let answer = come_back(port, state);
        drop(slow);
        vec![answer]
    });
    let mut harness = Harness::start(Setup { request_time, timeout, ..setup });
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    assert!(harness.browsed()[0].starts_with("HTTP/1.1 200 OK"));
    assert_eq!(targets(&harness.requests()), [START, FINISH]);
}

#[test]
fn a_connection_that_sends_nothing_in_time_is_answered_and_closed() {
    let setup =
        Setup { request_time: Duration::ZERO, ..Setup::new(|port, _| vec![visit(port, "")]) };
    let mut harness = Harness::start(setup);
    let pending = harness.submit(provider_sign_in(1));
    // The listener answered the silent connection and closed it, and is still waiting.
    let answers = harness.browsed();
    assert!(answers[0].starts_with("HTTP/1.1 408"), "{}", answers[0]);
    assert_eq!(harness.run(cancel(2, 1)), Ok(Answer::Done));
    assert_eq!(harness.wait(pending), Err(Failure::Unreachable));
    assert_eq!(targets(&harness.requests()), [START]);
}

#[test]
fn an_error_word_ends_the_sign_in_without_an_exchange() {
    let mut harness = Harness::start(Setup::new(|port, state| {
        vec![visit(port, &get(&format!("/signed-in?state={state}&error=not_linked")))]
    }));
    let outcome = harness.run(provider_sign_in(1));
    assert_eq!(outcome, Err(Failure::Provider(ProviderSignInError::NotLinked)));
    assert!(harness.browsed()[0].starts_with("HTTP/1.1 200 OK"));
    assert!(!harness.client.is_signed_in());
    assert_eq!(targets(&harness.requests()), [START]);
}

#[test]
fn a_cancel_before_the_browser_comes_back_exchanges_nothing_and_closes_the_listener() {
    let mut harness = Harness::start(Setup::new(|_, _| Vec::new()));
    let pending = harness.submit(provider_sign_in(1));
    harness.browsed();
    assert_eq!(harness.run(cancel(2, 1)), Ok(Answer::Done));
    assert_eq!(harness.wait(pending), Err(Failure::Unreachable));
    assert!(!harness.client.is_signed_in());
    let port = port_of(&harness.opened()[0]);
    assert_eq!(come_back(port, OTHER_STATE), "refused");
    assert_eq!(targets(&harness.requests()), [START]);
}

/// A sign-in with a password, as request `id`.
fn password_sign_in(id: u64) -> Effect {
    let credentials = Credentials {
        tenant: "acme".to_owned(),
        email: "admin@acme.test".to_owned(),
        password: "secret".to_owned(),
        code: None,
    };
    effect(id, Request::SignIn(credentials))
}

#[test]
fn a_cancel_while_the_exchange_is_on_the_wire_ends_its_session_and_not_a_newer_one() {
    let (arrived, finish_arrived) = oneshot::channel();
    let (go, gone) = mpsc::channel();
    let setup = Setup {
        gate: Some(Gate { arrived, go: gone }),
        ..Setup::new(|port, state| vec![come_back(port, state)])
    };
    let harness = Harness::start(setup);
    let mut pending = harness.submit(provider_sign_in(1));
    let exchanging = async {
        let first = race(finish_arrived, &mut pending);
        tokio::time::timeout(Duration::from_secs(30), first).await
    };
    match harness.runtime.block_on(exchanging) {
        Ok(Either::Left(arrived)) => arrived.unwrap(),
        Ok(Either::Right(outcome)) => panic!("ended before the exchange: {outcome:?}"),
        Err(_elapsed) => panic!("the exchange was never sent"),
    }
    let cancelled = harness.submit(cancel(2, 1));
    // A password sign-in sent after the cancel, while the exchange is still out.
    let password = harness.submit(password_sign_in(3));
    go.send(()).unwrap();
    assert_eq!(harness.wait(pending), Err(Failure::Unreachable));
    assert_eq!(harness.wait(cancelled), Ok(Answer::Done));
    assert_eq!(harness.wait(password), Ok(Answer::SignedIn));
    assert!(harness.client.is_signed_in());
    let seen = harness.requests();
    assert_eq!(targets(&seen), [START, FINISH, SIGN_OUT, SIGN_IN]);
    assert_eq!(seen[2].header("authorization"), Some("Bearer provider-access"));
}

#[test]
fn the_wait_for_the_browser_ends_when_its_time_is_up() {
    let setup = Setup { timeout: Duration::ZERO, ..Setup::new(|_, _| Vec::new()) };
    let harness = Harness::start(setup);
    let outcome = harness.run(provider_sign_in(1));
    assert_eq!(outcome, Err(Failure::Provider(ProviderSignInError::Expired)));
    assert!(!harness.client.is_signed_in());
    assert_eq!(targets(&harness.requests()), [START]);
}

#[test]
fn a_page_the_browser_may_not_be_sent_to_is_never_opened() {
    for page in ["http://login.example/authorize", "file:///etc/passwd"] {
        let setup = Setup { provider_page: page, ..Setup::new(|_, _| Vec::new()) };
        let harness = Harness::start(setup);
        let outcome = harness.run(provider_sign_in(1));
        assert_eq!(outcome, Err(Failure::Provider(ProviderSignInError::Unavailable)), "{page}");
        assert!(harness.opened().is_empty(), "{page}");
        assert_eq!(targets(&harness.requests()), [START]);
    }
}

#[test]
fn the_methods_need_no_session_and_leave_the_session_count_alone() {
    let harness = Harness::start(Setup::new(|_, _| Vec::new()));
    let before = harness.backend.sessions.load(Ordering::SeqCst);
    let outcome = harness.run(effect(1, Request::SignInMethods { tenant: "acme".to_owned() }));
    let provider =
        Some(SignInProvider { label: "Contoso".to_owned(), kind: SignInProviderKind::Browser });
    assert_eq!(outcome, Ok(Answer::SignInMethods(SignInMethods { password: false, provider })));
    assert_eq!(harness.backend.sessions.load(Ordering::SeqCst), before);
    let seen = harness.requests();
    assert_eq!(targets(&seen), [METHODS]);
    assert!(seen[0].body.contains(r#""tenant":"acme""#));
}

#[test]
fn a_cancel_sent_before_the_screen_took_the_answer_ends_the_session() {
    let harness = Harness::start(Setup::new(|port, state| vec![come_back(port, state)]));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    assert_eq!(harness.run(cancel(2, 1)), Ok(Answer::Done));
    assert!(!harness.client.is_signed_in());
    let seen = harness.requests();
    assert_eq!(targets(&seen), [START, FINISH, SIGN_OUT]);
    assert_eq!(seen[2].header("authorization"), Some("Bearer provider-access"));
}

#[test]
fn a_late_cancel_leaves_a_newer_session_alone() {
    let harness = Harness::start(Setup::new(|port, state| vec![come_back(port, state)]));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    assert_eq!(harness.run(password_sign_in(2)), Ok(Answer::SignedIn));
    assert_eq!(harness.run(cancel(3, 1)), Ok(Answer::Done));
    assert!(harness.client.is_signed_in());
    assert_eq!(targets(&harness.requests()), [START, FINISH, SIGN_IN]);
}

#[test]
fn a_late_cancel_leaves_a_newer_directory_session_alone() {
    let harness = Harness::start(Setup::new(|port, state| vec![come_back(port, state)]));
    assert_eq!(harness.run(provider_sign_in(1)), Ok(Answer::SignedIn));
    let credentials = Credentials {
        tenant: "acme".to_owned(),
        email: "ana".to_owned(),
        password: "secret".to_owned(),
        code: None,
    };
    let directory = effect(2, Request::DirectorySignIn(credentials));
    assert_eq!(harness.run(directory), Ok(Answer::SignedIn));
    assert_eq!(harness.run(cancel(3, 1)), Ok(Answer::Done));
    assert!(harness.client.is_signed_in());
    assert_eq!(targets(&harness.requests()), [START, FINISH, DIRECTORY]);
}
