// SPDX-License-Identifier: AGPL-3.0-only
//! A server on this machine for the tests: it answers the requests it accepts, one per
//! connection, with canned answers in order, and gives back what each request sent.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};

use crate::client::Client;

/// One canned answer: its status line (`200 OK`), any headers beyond the transport's (each
/// ending in `\r\n`) and its body; or no answer at all.
pub(crate) enum Canned {
    /// Answer so.
    Answer { status: &'static str, headers: String, body: String },
    /// Read the request, then close the connection without answering: the answer is lost.
    Lost,
    /// Answer with this status and the start of `body`, announcing more than is sent, then
    /// close: the body is cut short after the status arrived.
    CutShort { status: &'static str, body: String },
    /// Write this whole answer as it is, status line, headers and body, then close: for an
    /// answer that is not JSON or announces no `content-length` (its body then ends at the
    /// close).
    Raw(String),
}

impl Canned {
    /// A `200 OK` with `body` and the extra `headers`.
    pub(crate) fn ok(headers: &str, body: String) -> Self {
        Self::Answer { status: "200 OK", headers: headers.to_owned(), body }
    }
}

/// What one request sent: its head (request line and headers) lower-cased, and its body.
#[derive(Debug)]
pub(crate) struct Sent {
    pub(crate) head: String,
    pub(crate) body: String,
}

/// A listener on a free port of this machine and a client of it, with no retries.
pub(crate) fn listener_and_client() -> (TcpListener, Client) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let client = Client::new(&base).unwrap().with_retry_policy(crate::RetryPolicy::NONE);
    (listener, client)
}

/// The base URL of a port of this machine nothing listens on: a free one is bound, its address
/// taken and the listener dropped, so a connection to it is refused (no request is sent),
/// without counting on a fixed port being closed.
pub(crate) fn closed_base() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

/// Accepts one connection per answer in `answers` and answers it so. The listener is closed
/// once the last connection is accepted, before its answer is written, so a request the client
/// sends after reading the last answer (a retry) is certainly refused, with no timing to it.
/// Gives back what the requests sent.
pub(crate) fn serve(listener: TcpListener, answers: Vec<Canned>) -> JoinHandle<Vec<Sent>> {
    thread::spawn(move || {
        let last = answers.len().saturating_sub(1);
        let mut listener = Some(listener);
        let mut sent = Vec::new();
        for (index, canned) in answers.into_iter().enumerate() {
            let (stream, _) = listener.as_ref().unwrap().accept().unwrap();
            if index == last {
                drop(listener.take());
            }
            let mut reader = BufReader::new(stream);
            sent.push(read_request(&mut reader));
            answer(reader.get_mut(), canned);
        }
        sent
    })
}

/// Writes `canned` to `stream` (nothing for a lost answer, a raw one as it is); the stream is
/// closed when dropped.
fn answer(stream: &mut std::net::TcpStream, canned: Canned) {
    let (status, headers, body, announced) = match canned {
        Canned::Lost => return,
        Canned::Raw(answer) => {
            stream.write_all(answer.as_bytes()).unwrap();
            return;
        }
        Canned::Answer { status, headers, body } => {
            let length = body.len();
            (status, headers, body, length)
        }
        Canned::CutShort { status, body } => {
            let length = body.len().saturating_mul(2).saturating_add(1);
            (status, String::new(), body, length)
        }
    };
    let head = format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\n");
    let answer =
        format!("{head}connection: close\r\n{headers}content-length: {announced}\r\n\r\n{body}");
    stream.write_all(answer.as_bytes()).unwrap();
}

/// One request's head and body.
fn read_request(reader: &mut BufReader<std::net::TcpStream>) -> Sent {
    let mut head = String::new();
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
        head.push_str(&line.to_ascii_lowercase());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Sent { head, body: String::from_utf8(body).unwrap() }
}

/// The envelope of a successful answer carrying `data`.
pub(crate) fn envelope(data: &serde_json::Value) -> String {
    let meta = serde_json::json!({"request_id": "r1", "cursor": null, "has_more": null});
    serde_json::json!({"data": data, "error": null, "meta": meta}).to_string()
}
