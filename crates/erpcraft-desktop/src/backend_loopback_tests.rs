// SPDX-License-Identifier: AGPL-3.0-only
//! The session guard through the real client, against a server on this machine the test opens.
//! It answers a sign-in and a refresh with a session and anything else `401`. When the request
//! the test names arrives, the server moves the backend's session generation on before
//! answering, as a sign-out or sign-in started at that moment would. The requests it was sent
//! show whether the backend refreshed or sent the request again afterwards.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};

use erpcraft_client::Client;
use erpcraft_ui::{Backend, Outcome};
use erpcraft_ui_model::{Answer, Credentials, Failure, Request};
use tokio::runtime::{Builder, Runtime};

use super::ClientBackend;

const SIGN_IN: &str = "POST /api/v1/auth/sign-in";
const REFRESH: &str = "POST /api/v1/auth/refresh";
const LIST: &str = "GET /api/v1/companies";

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

/// Reads one request from `reader`; its method and path, or `None` for a connection that sent
/// nothing (the test's signal that it is done).
fn request_target(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap() == 0 {
        return None;
    }
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut parts = first.split_whitespace();
    Some(format!("{} {}", parts.next().unwrap(), parts.next().unwrap()))
}

/// The status line and body the server answers `target` with.
fn answer_for(target: &str) -> (&'static str, &'static str) {
    if target == SIGN_IN || target == REFRESH {
        ("HTTP/1.1 200 OK", SESSION)
    } else {
        ("HTTP/1.1 401 Unauthorized", EXPIRED)
    }
}

/// Serves one request per connection until a connection sends nothing; moves `generation` on
/// when `bump_on` first arrives. Returns every request's method and path, in order. Each is
/// noted before it is answered, so every request the backend made is noted by the time the
/// backend's outcome comes back.
fn serve(
    listener: TcpListener,
    generation: Arc<AtomicU64>,
    bump_on: Option<&'static str>,
) -> JoinHandle<Vec<String>> {
    thread::spawn(move || {
        let mut seen = Vec::new();
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let Some(target) = request_target(&mut reader) else { break };
            if bump_on == Some(target.as_str()) && !seen.iter().any(|earlier| earlier == &target) {
                generation.fetch_add(1, Ordering::SeqCst);
            }
            let (status, body) = answer_for(&target);
            seen.push(target);
            let head = format!("{status}\r\ncontent-type: application/json\r\nconnection: close");
            let answer = format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            reader.get_mut().write_all(answer.as_bytes()).unwrap();
        }
        seen
    })
}

/// A backend over a client for `address`, on `runtime`.
fn backend(runtime: &Runtime, address: SocketAddr) -> ClientBackend {
    let client = {
        let _entered = runtime.enter();
        Client::new(&format!("http://{address}")).unwrap()
    };
    ClientBackend::new(client, runtime.handle().clone())
}

/// Signs in, then lists companies, with the server moving the session generation on when
/// `bump_on` arrives. The list's outcome, and the requests the server was sent.
fn list_after_sign_in(bump_on: Option<&'static str>) -> (Outcome, Vec<String>) {
    let runtime = Builder::new_multi_thread().enable_all().build().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let backend = backend(&runtime, address);
    let server = serve(listener, Arc::clone(&backend.sessions), bump_on);
    let credentials = Credentials {
        tenant: "acme".to_owned(),
        email: "ana@acme.test".to_owned(),
        password: "secret".to_owned(),
    };
    let signed_in = runtime.block_on(backend.run(Request::SignIn(credentials)));
    assert_eq!(signed_in, Ok(Answer::SignedIn));
    let list = Request::List { path: "companies".to_owned(), cursor: None };
    let outcome = runtime.block_on(backend.run(list));
    // A connection that sends nothing ends the server.
    drop(TcpStream::connect(address).unwrap());
    (outcome, server.join().unwrap())
}

#[test]
fn a_request_refused_after_the_session_moved_is_neither_refreshed_nor_sent_again() {
    let (outcome, seen) = list_after_sign_in(Some(LIST));
    assert_eq!(outcome, Err(Failure::SignedOut));
    assert_eq!(seen, [SIGN_IN, LIST]);
}

#[test]
fn a_session_that_moved_during_the_refresh_is_not_sent_the_request_again() {
    let (outcome, seen) = list_after_sign_in(Some(REFRESH));
    assert_eq!(outcome, Err(Failure::SignedOut));
    assert_eq!(seen, [SIGN_IN, LIST, REFRESH]);
}

#[test]
fn a_request_refused_under_its_own_session_is_refreshed_and_sent_again() {
    // The control: with nothing moving the session, the same server sees the second send.
    let (outcome, seen) = list_after_sign_in(None);
    assert_eq!(outcome, Err(Failure::SignedOut));
    assert_eq!(seen, [SIGN_IN, LIST, REFRESH, LIST]);
}
