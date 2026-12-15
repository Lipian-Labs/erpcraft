// SPDX-License-Identifier: AGPL-3.0-only
//! The listener the browser comes back to after a sign-in at the provider: a port of 127.0.0.1
//! the system picks, where the server sends the browser to
//! `GET /signed-in?state=<state>&code=<code>` (or `error=<word>` in place of the code).
//!
//! - **Only the sign-in's own request ends the wait:** `GET` on `erpcraft_api::LOOPBACK_PATH`
//!   with the state this sign-in made. Anything else (another path or method, a wrong or
//!   missing state, a malformed request) gets a short fixed refusal and the listener goes on
//!   waiting, so a stray request (a favicon, another program probing the port) cannot end or
//!   spoil the sign-in. The state is compared through `ProviderSecrets::is_state`, over every
//!   byte with no early exit.
//! - **No connection holds it up.** Each connection is read in a task of its own, at most 16 at
//!   once (one more is closed at once), each request head bounded to 8 KiB and to the time the
//!   caller gives, the answer's writing too. A connection that is slow, silent or too large
//!   loses only itself.
//! - **A fixed page.** The browser is told it may close the window; nothing from the request is
//!   in any answer, which carries a content security policy that allows nothing,
//!   `Cache-Control: no-store` and `Referrer-Policy: no-referrer`.
//! - **One answer.** The first request that ends the wait ends the listener: the port is closed
//!   and the connections still being read are dropped.
//!
//! Nothing here writes a state, a code or a request anywhere; [`Callback`]'s `Debug` hides the
//! code.

use std::fmt;
use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use erpcraft_api::{LOOPBACK_PATH, ProviderSignInError};
use erpcraft_client::ProviderSecrets;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use super::race::{Either, race};

/// The longest request head read: request line and headers.
const MAX_HEAD_BYTES: usize = 8 * 1024;
/// How much is read at a time.
const READ_CHUNK: usize = 1024;
/// The most connections read at once.
const MAX_CONNECTIONS: usize = 16;
/// Where a request head ends.
const HEAD_END: &[u8] = b"\r\n\r\n";
/// The page the browser shows once it has brought the answer back.
const DONE_PAGE: &str = concat!(
    "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">",
    "<title>ERPCraft</title></head><body>",
    "<p>You can close this window and go back to ERPCraft.</p></body></html>",
);
/// The policy every answer carries: the page may load, run, frame or send nothing.
const SECURITY_POLICY: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// What the browser brought back with this sign-in's state. Its `Debug` hides the code.
pub(crate) enum Callback {
    /// The one-time code to exchange for a session.
    Code(String),
    /// Why there is no code.
    Error(ProviderSignInError),
}

impl fmt::Debug for Callback {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(_) => formatter.write_str("Code(..)"),
            Self::Error(error) => formatter.debug_tuple("Error").field(error).finish(),
        }
    }
}

/// The listener, bound and not yet waiting.
pub(crate) struct CallbackListener {
    listener: TcpListener,
}

impl CallbackListener {
    /// A listener on a port of 127.0.0.1 the system picks.
    ///
    /// # Errors
    /// The system's, when no port could be bound.
    pub(crate) async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        Ok(Self { listener })
    }

    /// The port it listens on.
    ///
    /// # Errors
    /// The system's, when the socket's address cannot be read.
    pub(crate) fn port(&self) -> io::Result<u16> {
        self.listener.local_addr().map(|address| address.port())
    }

    /// Waits for the request that carries `secrets`' state, each request head read within
    /// `request_time`, and gives what it brought. The listener is closed when this returns.
    ///
    /// # Errors
    /// The system's, when the listener itself fails. A connection broken off before it was
    /// accepted is passed over.
    pub(crate) async fn wait(
        self,
        secrets: Arc<ProviderSecrets>,
        request_time: Duration,
    ) -> io::Result<Callback> {
        let mut connections = JoinSet::new();
        loop {
            // A connection that finished goes first: once the answer is in, no connection
            // accepted after it is read.
            let next = race(next_finished(&mut connections), self.listener.accept()).await;
            match next {
                Either::Left(Some(callback)) => return Ok(callback),
                Either::Left(None) => {}
                // One too many is dropped, which closes it.
                Either::Right(Ok((stream, _))) if connections.len() < MAX_CONNECTIONS => {
                    connections.spawn(serve(stream, Arc::clone(&secrets), request_time));
                }
                Either::Right(Ok(_)) => {}
                Either::Right(Err(error)) if is_one_connections(&error) => {}
                Either::Right(Err(error)) => return Err(error),
            }
        }
    }
}

/// Whether `error`, from accepting a connection, is about that connection alone: whoever made it
/// broke it off before it was accepted. The listener is sound and waits on.
fn is_one_connections(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset)
}

/// What the next connection to finish brought, if anything; waits for ever while none is being
/// read.
async fn next_finished(connections: &mut JoinSet<Option<Callback>>) -> Option<Callback> {
    if connections.is_empty() {
        std::future::pending::<()>().await;
    }
    match connections.join_next().await {
        Some(Ok(callback)) => callback,
        // A connection's task that ended otherwise brought nothing.
        Some(Err(_)) | None => None,
    }
}

/// Reads one request from `stream`, answers it, and gives what it brought when it is this
/// sign-in's.
async fn serve(
    mut stream: TcpStream,
    secrets: Arc<ProviderSecrets>,
    time: Duration,
) -> Option<Callback> {
    let head = match tokio::time::timeout(time, read_head(&mut stream)).await {
        Ok(Ok(head)) => head,
        Ok(Err(Unread::TooLarge)) => return respond(&mut stream, Page::TooLarge, time).await,
        Ok(Err(Unread::Closed)) => return None,
        Err(_elapsed) => return respond(&mut stream, Page::TimedOut, time).await,
    };
    let (page, callback) = judge(&head, &secrets);
    respond(&mut stream, page, time).await;
    callback
}

/// Why no request head was read.
enum Unread {
    /// The connection ended (or failed) before the head did.
    Closed,
    /// The head is longer than [`MAX_HEAD_BYTES`].
    TooLarge,
}

/// The request head: everything up to and including the empty line, read a chunk at a time.
async fn read_head(stream: &mut TcpStream) -> Result<Vec<u8>, Unread> {
    let mut head = Vec::with_capacity(READ_CHUNK);
    let mut chunk = [0_u8; READ_CHUNK];
    loop {
        let read = stream.read(&mut chunk).await.map_err(|_failed| Unread::Closed)?;
        let Some(arrived) = chunk.get(..read).filter(|arrived| !arrived.is_empty()) else {
            return Err(Unread::Closed);
        };
        head.extend_from_slice(arrived);
        if let Some(end) = head.windows(HEAD_END.len()).position(|window| window == HEAD_END) {
            if end > MAX_HEAD_BYTES {
                return Err(Unread::TooLarge);
            }
            head.truncate(end);
            return Ok(head);
        }
        if head.len() > MAX_HEAD_BYTES.saturating_add(HEAD_END.len()) {
            return Err(Unread::TooLarge);
        }
    }
}

/// The fixed answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    /// The sign-in's own request: the window may be closed.
    Done,
    /// Not a request this listener understands, or not this sign-in's state.
    BadRequest,
    /// Another path.
    NotFound,
    /// Another method.
    MethodNotAllowed,
    /// The head did not arrive in time.
    TimedOut,
    /// The head is too long.
    TooLarge,
}

impl Page {
    /// Its status line's status and its body.
    fn status_and_body(self) -> (&'static str, &'static str) {
        match self {
            Self::Done => ("200 OK", DONE_PAGE),
            Self::BadRequest => ("400 Bad Request", "Bad request."),
            Self::NotFound => ("404 Not Found", "Not found."),
            Self::MethodNotAllowed => ("405 Method Not Allowed", "Method not allowed."),
            Self::TimedOut => ("408 Request Timeout", "Request timeout."),
            Self::TooLarge => ("431 Request Header Fields Too Large", "Request too large."),
        }
    }

    /// The whole answer, headers and body.
    fn answer(self) -> String {
        let (status, body) = self.status_and_body();
        let kind = if self == Self::Done { "text/html" } else { "text/plain" };
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\n\
             Content-Length: {length}\r\nContent-Security-Policy: {SECURITY_POLICY}\r\n\
             Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
             X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
            length = body.len(),
        )
    }
}

/// Writes `page` and closes the connection, within `time`. Gives nothing: what a refused or
/// unread request brought.
async fn respond(stream: &mut TcpStream, page: Page, time: Duration) -> Option<Callback> {
    let answer = page.answer();
    let writing = async {
        stream.write_all(answer.as_bytes()).await?;
        stream.shutdown().await
    };
    // A browser that went away or reads too slowly gets no answer; nothing waits for it.
    let _written_or_not = tokio::time::timeout(time, writing).await;
    None
}

/// The answer to request `head`, and what it brought when it is this sign-in's.
fn judge(head: &[u8], secrets: &ProviderSecrets) -> (Page, Option<Callback>) {
    match callback_of(head, secrets) {
        Ok(callback) => (Page::Done, Some(callback)),
        Err(page) => (page, None),
    }
}

/// What `head` brought, or the refusal it gets.
fn callback_of(head: &[u8], secrets: &ProviderSecrets) -> Result<Callback, Page> {
    let line = head.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let line = std::str::from_utf8(line).map_err(|_not_text| Page::BadRequest)?.trim_end();
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(_version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Page::BadRequest);
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != LOOPBACK_PATH {
        return Err(Page::NotFound);
    }
    if method != "GET" {
        return Err(Page::MethodNotAllowed);
    }
    let parameters = Parameters::read(query).ok_or(Page::BadRequest)?;
    let state_matches = parameters.state.as_deref().is_some_and(|state| secrets.is_state(state));
    if !state_matches {
        return Err(Page::BadRequest);
    }
    Ok(parameters.callback())
}

/// The parameters of the query the listener reads; others are ignored.
#[derive(Default)]
struct Parameters {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

impl Parameters {
    /// The parameters of `query`, decoded as a form (`%XX` and `+`); `None` when one of them
    /// comes twice or does not decode to text.
    fn read(query: &str) -> Option<Self> {
        let mut parameters = Self::default();
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let slot = match decode(name)?.as_str() {
                "state" => &mut parameters.state,
                "code" => &mut parameters.code,
                "error" => &mut parameters.error,
                _ => continue,
            };
            if slot.replace(decode(value)?).is_some() {
                return None;
            }
        }
        Some(parameters)
    }

    /// What a request with this sign-in's state brought: its code, or the word it gave. A word
    /// this program does not know, or neither or both of code and word, come from a server
    /// that did not answer as it should.
    fn callback(self) -> Callback {
        match (self.code, self.error) {
            (Some(code), None) if !code.is_empty() => Callback::Code(code),
            (None, Some(word)) => Callback::Error(
                ProviderSignInError::from_word(&word).unwrap_or(ProviderSignInError::Unavailable),
            ),
            _ => Callback::Error(ProviderSignInError::Unavailable),
        }
    }
}

/// `text` decoded as a form value: `%XX` is the byte it names, `+` a space. `None` for a `%`
/// not followed by two hex digits, or bytes that are not UTF-8.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        let decoded = match byte {
            b'+' => b' ',
            b'%' => {
                let high = hex_digit(rest.next()?)?;
                let low = hex_digit(rest.next()?)?;
                high.checked_mul(16)?.checked_add(low)?
            }
            other => other,
        };
        bytes.push(decoded);
    }
    String::from_utf8(bytes).ok()
}

/// The value of a hex digit.
fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).and_then(|value| u8::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(line: &str) -> Vec<u8> {
        format!("{line}\r\nHost: 127.0.0.1").into_bytes()
    }

    #[test]
    fn a_connection_broken_off_early_does_not_end_the_wait() {
        let is_passed_over = |kind: io::ErrorKind| is_one_connections(&kind.into());
        assert!(is_passed_over(io::ErrorKind::ConnectionAborted));
        assert!(is_passed_over(io::ErrorKind::ConnectionReset));
        assert!(!is_passed_over(io::ErrorKind::OutOfMemory));
    }

    #[test]
    fn the_sign_ins_own_request_brings_its_code_or_its_word() {
        let secrets = ProviderSecrets::random().unwrap();
        let state = secrets.state();
        let coded = head(&format!("GET /signed-in?state={state}&code=a%2Bb+c HTTP/1.1"));
        let Ok(Callback::Code(code)) = callback_of(&coded, &secrets) else { panic!() };
        assert_eq!(code, "a+b c");
        let refused = head(&format!("GET /signed-in?error=not_linked&state={state} HTTP/1.1"));
        let callback = callback_of(&refused, &secrets);
        assert!(matches!(callback, Ok(Callback::Error(ProviderSignInError::NotLinked))));
    }

    #[test]
    fn a_malformed_answer_with_the_right_state_reads_as_unavailable() {
        let secrets = ProviderSecrets::random().unwrap();
        let state = secrets.state();
        for query in [
            format!("state={state}"),
            format!("state={state}&code="),
            format!("state={state}&code=x&error=refused"),
            format!("state={state}&error=gone_fishing"),
        ] {
            let request = head(&format!("GET /signed-in?{query} HTTP/1.1"));
            let callback = callback_of(&request, &secrets);
            assert!(
                matches!(callback, Ok(Callback::Error(ProviderSignInError::Unavailable))),
                "{query}"
            );
        }
    }

    #[test]
    fn other_requests_are_refused_without_ending_the_wait() {
        let secrets = ProviderSecrets::random().unwrap();
        let state = secrets.state();
        let other = ProviderSecrets::random().unwrap();
        let cases = [
            ("GET /favicon.ico HTTP/1.1".to_owned(), Page::NotFound),
            (format!("POST /signed-in?state={state}&code=x HTTP/1.1"), Page::MethodNotAllowed),
            (format!("GET /signed-in?state={}&code=x HTTP/1.1", other.state()), Page::BadRequest),
            ("GET /signed-in?code=x HTTP/1.1".to_owned(), Page::BadRequest),
            (
                format!("GET /signed-in?state={state}&state={state}&code=x HTTP/1.1"),
                Page::BadRequest,
            ),
            (format!("GET /signed-in?state={state}&code=%zz HTTP/1.1"), Page::BadRequest),
            ("GET /signed-in".to_owned(), Page::BadRequest),
            ("".to_owned(), Page::BadRequest),
        ];
        for (line, page) in cases {
            assert_eq!(judge(&head(&line), &secrets).0, page, "{line}");
            assert!(judge(&head(&line), &secrets).1.is_none(), "{line}");
        }
    }

    #[test]
    fn every_answer_is_fixed_and_locked_down() {
        for page in [Page::Done, Page::BadRequest, Page::NotFound, Page::TimedOut] {
            let answer = page.answer();
            assert!(answer.contains("\r\nCache-Control: no-store\r\n"), "{answer}");
            assert!(answer.contains("\r\nReferrer-Policy: no-referrer\r\n"), "{answer}");
            assert!(answer.contains("\r\nContent-Security-Policy: default-src 'none';"));
            let (head, body) = answer.split_once("\r\n\r\n").unwrap();
            assert!(head.contains(&format!("\r\nContent-Length: {}\r\n", body.len())), "{head}");
        }
        assert!(Page::Done.answer().contains("You can close this window"));
    }

    /// What reading a request head of `length` bytes, then its end, gives: its length.
    async fn read_head_of(length: usize) -> Result<usize, Unread> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let sender = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            let request = [vec![b'a'; length], HEAD_END.to_vec()].concat();
            std::io::Write::write_all(&mut stream, &request).unwrap();
            stream
        });
        let (mut stream, _) = listener.accept().await.unwrap();
        let read = read_head(&mut stream).await;
        drop(sender.join().unwrap());
        read.map(|head| head.len())
    }

    #[test]
    fn a_head_too_long_is_refused_though_its_end_came_with_it() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let longest = runtime.block_on(read_head_of(MAX_HEAD_BYTES));
        assert!(matches!(longest, Ok(MAX_HEAD_BYTES)));
        let longer = runtime.block_on(read_head_of(MAX_HEAD_BYTES + 1));
        assert!(matches!(longer, Err(Unread::TooLarge)));
    }

    #[test]
    fn the_debug_of_a_code_hides_it() {
        let shown = format!("{:?}", Callback::Code("secret-code".to_owned()));
        assert!(!shown.contains("secret"), "{shown}");
    }
}
