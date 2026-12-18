// SPDX-License-Identifier: AGPL-3.0-only
//! The server on this machine the loopback tests run the backend against (`loopback_tests.rs`,
//! `two_factor_tests.rs`), and the harness that signs in through it. The server answers a
//! sign-in and a refresh with a session and every other request as the test's script says (an
//! answer, an answer whose body is cut short, or the connection closed once the request is read),
//! and notes each request's method, path, headers and body before it answers, so every request
//! the backend made is noted by the time its outcome comes back. The runtime is a current-thread
//! one: a spawned task runs only while the test drives it, so what happens between `run` and the
//! drive is certain. The client retries nothing unless a test says so (`RetryPolicy::NONE`), so
//! the server sees each attempt the backend makes and no other.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use erpcraft_client::{Client, RetryPolicy};
use erpcraft_ui::{Backend, Outcome};
use erpcraft_ui_model::{Answer, Credentials, Effect, Request, RequestId};
use tokio::runtime::{Builder, Runtime};

use super::ClientBackend;
use super::keys::{Clock, FakeClock, WriteKeys};

pub(super) const SIGN_IN: &str = "POST /api/v1/auth/sign-in";
pub(super) const DIRECTORY: &str = "POST /api/v1/auth/directory/sign-in";
pub(super) const REFRESH: &str = "POST /api/v1/auth/refresh";

/// A session, as the server sends it for a sign-in or a refresh.
pub(super) const SESSION: &str = concat!(
    r#"{"data":{"access_token":"access","access_expires_at":"2026-12-13T10:00:00Z","#,
    r#""refresh_token":"refresh","refresh_expires_at":"2026-12-20T10:00:00Z"},"#,
    r#""error":null,"meta":{"request_id":"r1","cursor":null,"has_more":null}}"#,
);

/// The refusal of an expired access token.
pub(super) const EXPIRED: &str = concat!(
    r#"{"data":null,"error":{"code":"UNAUTHENTICATED","message":"The session has expired.","#,
    r#""details":[]},"meta":{"request_id":"r2","cursor":null,"has_more":null}}"#,
);

/// The server failing for a moment.
pub(super) const UNAVAILABLE: &str = concat!(
    r#"{"data":null,"error":{"code":"UNAVAILABLE","message":"Try again shortly.","#,
    r#""details":[]},"meta":{"request_id":"r6","cursor":null,"has_more":null}}"#,
);

/// What the server does with a request.
pub(super) enum Reply {
    /// Answers with this status line's status, an `ETag` if given, and this body.
    Answer { status: &'static str, etag: Option<&'static str>, body: &'static str },
    /// Answers with this status line's status and this body, announced as longer than it is,
    /// then closes the connection: the body is cut short after its status arrived.
    CutShort { status: &'static str, body: &'static str },
    /// Closes the connection without answering, once the request is read.
    Close,
}

/// The test's script: the reply to a request (its method and path), given how many requests
/// with the same method and path came before it. Sign-in and refresh are answered for it.
pub(super) type Script = fn(&str, usize) -> Reply;

/// A request as the server read it.
pub(super) struct Seen {
    /// Its method and path.
    pub(super) target: String,
    /// Its headers, names in lower case.
    pub(super) headers: Vec<(String, String)>,
    /// Its body, as text.
    pub(super) body: String,
}

impl Seen {
    /// The value of the header `name`.
    pub(super) fn header(&self, name: &str) -> Option<&str> {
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
    Some(Seen { target, headers, body: String::from_utf8(body).unwrap() })
}

/// Writes `reply` to the connection, or closes it.
fn answer(reader: BufReader<TcpStream>, reply: Reply) {
    let (status, etag, body, announced) = match reply {
        Reply::Close => return,
        Reply::Answer { status, etag, body } => (status, etag, body, body.len()),
        Reply::CutShort { status, body } => {
            (status, None, body, body.len().saturating_mul(2).saturating_add(1))
        }
    };
    let etag = etag.map(|tag| format!("\r\netag: {tag}")).unwrap_or_default();
    let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close");
    let text = format!("{head}{etag}\r\ncontent-length: {announced}\r\n\r\n{body}");
    reader.into_inner().write_all(text.as_bytes()).unwrap();
}

/// Moves the fake clocks on by `by` when the request `target` arrives with `before` requests
/// to the same target ahead of it, before it is answered: time passing while a send is out.
pub(super) struct Hook {
    pub(super) clock: Arc<FakeClock>,
    pub(super) target: &'static str,
    pub(super) before: usize,
    pub(super) by: Duration,
}

/// Serves one request per connection, as `script` says, until a connection sends nothing;
/// returns every request it read, in order.
pub(super) fn serve(listener: TcpListener, script: Script) -> JoinHandle<Vec<Seen>> {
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
pub(super) fn stop(address: SocketAddr, server: JoinHandle<Vec<Seen>>) -> Vec<Seen> {
    drop(TcpStream::connect(address).unwrap());
    server.join().unwrap()
}

/// A backend signed in to a server on this machine that follows `script`.
pub(super) struct Harness {
    pub(super) runtime: Runtime,
    pub(super) client: Client,
    pub(super) backend: ClientBackend,
    pub(super) address: SocketAddr,
    pub(super) server: JoinHandle<Vec<Seen>>,
}

/// How a harness is set up.
pub(super) struct Setup {
    /// What the server answers.
    pub(super) script: Script,
    /// Where the backend keeps its write keys (and on which clocks).
    pub(super) keys: WriteKeys,
    /// What the server does to the clocks while a request is out.
    pub(super) hook: Option<Hook>,
    /// The client's retries within one call.
    pub(super) policy: RetryPolicy,
}

impl Setup {
    /// A server following `script`, the system's clocks, and no retries in the client.
    pub(super) fn new(script: Script) -> Self {
        Self { script, keys: WriteKeys::default(), hook: None, policy: RetryPolicy::NONE }
    }

    /// The same, with the backend's keys on `clock` and `hook` run by the server.
    pub(super) fn on_clock(script: Script, clock: &Arc<FakeClock>, hook: Option<Hook>) -> Self {
        let keys = WriteKeys::with_clock(Arc::clone(clock) as Arc<dyn Clock>);
        Self { keys, hook, ..Self::new(script) }
    }
}

impl Harness {
    /// Starts the server and signs in through the backend.
    pub(super) fn signed_in(script: Script) -> Self {
        Self::start(Setup::new(script))
    }

    /// Starts the server as `setup` says and signs in through the backend.
    pub(super) fn start(setup: Setup) -> Self {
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
    pub(super) fn run(&self, effect: Effect) -> Outcome {
        self.runtime.block_on(self.backend.run(effect))
    }

    /// Ends the server and gives the requests it read.
    pub(super) fn requests(self) -> Vec<Seen> {
        stop(self.address, self.server)
    }
}

/// Ana's credentials at the tenant `acme`, with no second factor's code.
pub(super) fn credentials() -> Credentials {
    Credentials {
        tenant: "acme".to_owned(),
        email: "ana@acme.test".to_owned(),
        password: "secret".to_owned(),
        code: None,
    }
}

/// The first attempt of `request`, numbered `id`.
pub(super) fn first_attempt(id: u64, request: Request) -> Effect {
    Effect { id: RequestId(id), request, retry_of: None }
}

/// The targets of `seen`, in order.
pub(super) fn targets(seen: &[Seen]) -> Vec<&str> {
    seen.iter().map(|request| request.target.as_str()).collect()
}
